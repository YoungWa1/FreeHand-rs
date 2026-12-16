# providers / wsclient / calltrace 精确移植规格

源码：`E:\Agent\FreeHand\src\freehand\runtime\{providers.py,wsclient.py,calltrace.py}`
行号一律指 Python 源文件行号（`providers.py:NNN` 简写为 `LNNN`；`ws` = wsclient.py，`ct` = calltrace.py）。
标准库 only（除 Anthropic 用官方 `anthropic` SDK），必须能在 Python 3.9 导入 —— 这只影响"不要用 3.10 语法"，Rust 侧无约束。

> **0.1.4 更正（2026-12-10，优先于下文）**
>
> 本文的 `L###` 来自 0.1.1；0.1.4 的方法行号整体后移（`_text` L196、`Responses` L206、`Chat` L788、
> `MAX_TOKENS` L1092、`PROVIDERS` L1579）。**定位请用符号名，不要用 L### 直接跳转。**
>
> 0.1.4 的实质增量：
> - 第 4 类 provider `Copilot`（`providers.py:1532-1578`）；`PROVIDERS` 四项；
> - `_post` 默认 `User-Agent: freehand/0.1.4`（不是 urllib）；
> - `Chat.send` 对 `opencode.ai` 加 `x-opencode-session`；
> - `Anthropic.params` 为 `materialize_images(joined_results(sendable(items)))`，`effort none/off` → `thinking disabled`；
>   `anthropic_client(..., google=True)` 支持 Vertex `AnthropicVertex`；
> - `_chat_effort` 还含 `.mistral.ai` + `deepseek-v4`、`glm-5.2`、`minimax-m4` 三个分支。
> 下文与本节冲突处，以本节为准。

**Rust 侧总原则**：Python 用 `dict[str, Any]` 到处透传，Rust 必须选一条路：
`serde_json::Value`（最省事，保真度最高）> 强类型 struct + `#[serde(flatten)] extra: Map`（字段顺序会丢）。
字段顺序在这套代码里**有语义**：calltrace 的 `sha` 校验依赖 `json.dumps` 的插入顺序，见 §9.4。
建议：wire 层一律 `serde_json::Value` 且用 `preserve_order` feature 的 `Map`（IndexMap），否则 calltrace 校验通不过。

---

## 0. 模块依赖与调用方契约

`providers.py` 只 import 两个内部模块（L40-45）：

```python
from . import auth as _auth          # 仅 api_key() 用
from .calltrace import mark_cache_points
```
ImportError 时退化成 `import auth` / `import calltrace`（容器脚本模式）。Rust 侧不需要这两条分支。

### 0.1 provider 需要的 `agent` 属性（Rust 侧 `Agent` 必须提供）

| 属性 / 方法 | 类型 | 用途 | 行 |
|---|---|---|---|
| `agent.cfg` | `dict` | 全部配置读取 | 全文 |
| `agent.items` | `list[dict]` | 当前 transcript（provider 原生格式） | L201,287,846 |
| `agent.prompt` | `str` | system prompt / `instructions` | L290,845,1257 |
| `agent.tools` | `list[dict]` | 已转好的工具 spec（`name/description/parameters`） | L290,836,1240 |
| `agent.meta["session_id"]` | `str` | 必须是合法 UUID 字符串 | L299,313,889 |
| `agent.sending(body, key, cache_points=None)` | fn | 发给 calltrace；key = 列表字段名 | L315,892,1284 |
| `agent._on_stream(kind, data)` | fn | 流事件回调（显示用），kind 是 Responses 事件名 | L330,426,973 |
| `agent._check_cancel()` | fn | 取消检查，抛 Cancelled | L325,1303,1322,1355,1363 |
| `agent._resp` | socket/stream/None | 当前可中断的响应对象 | L392,598,1291 |
| `agent._steer` | `fn(str)->bool` 或 None | WS 模式下注入的"中途插话"入口 | L394,453 |
| `agent._last_transport` | `"http"`/`"websocket"` | L328,361 |
| `agent._response_started` | `bool` | L329,364,597,1290 |
| `agent._set_abort(fn|None)` | fn | 注册 socket 级 abort 回调 | L510-518 |
| `agent.fallback_http(detail)` | fn | WS 失败后降级提示 | L323,327 |
| `agent._cancel` | `threading.Event` | 有 `.is_set()` | L496 |
| `agent.steerable` | `bool` | 界面是否可输入（WS 模式开关） | L344 |
| `agent._ws_off` | `bool` | WS 已被禁用 | L344 |
| `agent._no_stream_options` | `bool` | 服务端拒绝 `stream_options` 后的记忆位 | L872,897 |
| `agent.account(resp)` | fn | WS 链中前面那些 response 的计费 | L435 |
| `agent.request_ends` | `list[int]` | 最近 3 次请求的 message 数（Claude cache 点） | L1283,1324 |
| `agent.handle_refusal` | 由 agent 调，不在此模块 | — | 注释 L1018 |

`agent.tools` 的每项是 `{"name","description","parameters"}`；两个 provider 各自再包一层（`Chat.tools` L835，`Anthropic.tools` L1238）。

### 0.2 归一化 response 结构（本模块唯一的"出参"）

```jsonc
{
  "output": [ /* provider 原生 output: Responses=item 列表, Chat=单个 message dict, Anthropic=content block 列表 */ ],
  "usage": {
    "input_tokens": 0,                       // 含 cached
    "input_tokens_details": {"cached_tokens": 0, "cache_write_tokens": 0},
    "output_tokens": 0,
    "output_tokens_details": {"reasoning_tokens": 0}
  },
  "status": "completed" | "incomplete",
  "incomplete_details": {...} | null,
  "refusal": {...} | null,
  "model": "..." | null,
  // Responses 独有: "stop_reason"、"input_transformations"、"id" 等，来自 response 对象整体
  // Responses WS 独有: "_steered": ["文本", ...]
}
```
`usage` 一律按 **Responses 形状**归一（cached 计入 input_tokens），注释见 L16-18。

---

## 1. 常量表（照抄）

| 名称 | 值 | 行 |
|---|---|---|
| `RESPONSES` | `"openai-responses"` | L47 |
| `ANTHROPIC` | `"anthropic"` | L47 |
| `CHAT` | `"openai-chat"` | L47 |
| `IMAGE_REMOVED` | `"[harness] an attached image was removed because the API rejected it as invalid image data]"` | L182 |
| `_OTHER_URL_IMAGE` | `"[harness] an image that was not inline data was left out when the transcript changed format"` | L1371 |
| `MAX_TOKENS` | `128000` | L1019 |
| `CACHE_BREAKPOINTS` | `4` | L1020 |
| `SYSTEM_MESSAGES` | `("claude-opus-5-5","claude-opus-5","claude-opus-4-8","claude-sonnet-5-5","claude-haiku-5-5","claude-fable-5-2","claude-fable-5-1","claude-fable-5","claude-mythos")` | L1022-1023 |
| `NO_ADAPTIVE_THINKING` | `("claude-haiku-4-5","claude-sonnet-4-5","claude-opus-4-5","claude-opus-4-1","claude-opus-4-0","claude-sonnet-4-0","claude-3")` | L1052-1053 |
| `_INTERLEAVED_HOSTS` | `("deepseek.com","moonshot.ai","moonshot.cn","kimi.ai","kimi.com","bigmodel.cn","z.ai","minimax.io","minimax.cn","minimaxi.com","aliyuncs.com","qwencloud.com")` | L616-617 |
| `_MISTRAL_MODELS` | `("mistral","codestral","devstral","ministral","pixtral")` | L621 |
| `PROVIDERS` | `{RESPONSES: Responses, CHAT: Chat, ANTHROPIC: Anthropic, COPILOT: Copilot}` | L1579 |
| `FORMAT_NAMES` | `{RESPONSES:"OpenAI Responses", ANTHROPIC:"Anthropic Messages", CHAT:"Chat Completions"}` | L1583 |
| `GUID` (ws) | `"258EAFA5-E914-47DA-95CA-C5AB0DC85B11"` | ws:L18 |
| `HOLE` (ct) | `"<items>"` | ct:L35 |

正则（原样）：

```python
_INTERLEAVED_RE = re.compile(
    r"^(?:deepseek-(?:reasoner|r\d|v3\.2|v[4-9]|flash)|kimi-k[2-9]|glm-(?:4\.[5-9]|[5-9])|"
    r"minimax-m[2-9]|qwen[3-9]|qwq)", re.I)                                            # L618-620
_ANTHROPIC_TOOL_ID = re.compile(r"^[a-zA-Z0-9_-]{1,64}$")                              # L1372
# 下列为内联 re.match，逐条抄：
r"gpt-(?:[6-9]|\d{2,})(?:[.\-]|$)"                                                     # L350 (steerable)
r"^(?:deepseek-(?:reasoner|r\d|v[4-9])|kimi-k[2-9]|glm-)"                              # L640 (fill_empty)
r"^claude-(?:opus|sonnet|haiku|fable)-(?:[6-9]|\d{2,})"                                # L1048 (takes_system)
```

---

## 2. 异常类型

```python
class StreamFailure(Exception):        # L50
    def __init__(self, code: str|None, body: str, retry_after: float|None = None)
    # super().__init__(f"{code or 'error'}: {body[:2000]}")
    # 属性: .code .body .retry_after
    # retry_after is None 时尝试: data=json.loads(body); error=data["error"] or data;
    #   retry_after = _retry_after({"Retry-After": float(error["retry_after_ms"])/1000})
    #   捕获 (ValueError, TypeError, KeyError, AttributeError) 静默

class StreamInterrupted(Exception):    # L67  流在 final event 之前结束 → 调用不可信，重试

class HTTPStatusError(Exception):      # L139
    def __init__(self, status: int, body: str, retry_after: float|None = None)
    # super().__init__(f"HTTP {status}")；属性 .status .body .retry_after
```

Rust 映射建议：三个都用 `thiserror`，但**必须保留携带的原始 body**（`ModelError` 要把它给模型看，见 agent.py）。`StreamInterrupted` 与 `StreamFailure` 必须是不同错误类型，因为重试判定不同（§7）。

---

## 3. SSE 解析：`iter_sse(lines)` — L71-91

签名：`Iterator[(event: str|None, data: str)]`，`lines` 是可迭代的 **bytes** 行。

算法（逐行照抄）：

1. `line = raw.decode("utf-8", "replace").rstrip("\r\n")` —— 只剥行尾 `\r\n`，空格保留。
2. `line == ""`（空行）：
   - 若 `data` 非空 → `yield (event, "\n".join(data))`；
   - 然后无条件 `event, data = None, []`，`continue`。
3. 以 `":"` 开头 → 注释，跳过。
4. `field, _, value = line.partition(":")`；`value` 若以单个空格开头则去掉该空格（只去一个）。
5. `field == "event"` → `event = value`；`field == "data"` → `data.append(value)`；其他字段忽略。
6. 循环结束后若 `data` 非空，再 `yield` 一次（**没有结尾空行的流也能收尾**）。

坑：
- `data:` 多行必须以 `\n` 拼接，不是 `""`。
- 只认小写 `event:` / `data:`，`Event:` 会被忽略。
- `[DONE]` 的处理在调用方（`data.strip()` 比较），不在这里。
- Rust 侧若用 `reqwest` + `bytes_stream()` 必须自己做**按行切分且保留跨 chunk 的半行**；`\r\n` / `\n` 混用都要能切。

---

## 4. `read_stream(lines, listener=None)` — L94-121（Responses 流装配）

把流式 Responses 调用装配成非流式会返回的那个 response 对象。

```python
items: list[tuple[int, dict]] = []
for event, data in iter_sse(lines):
    if data.strip() == "[DONE]": break
    d = json.loads(data)            # JSONDecodeError → continue（跳过坏块，不报错）
    kind = d.get("type") or event or ""
    if listener: listener(kind, d)                     # 每个事件都回调，含 [DONE] 之前的
    if kind == "response.output_item.done" and isinstance(d.get("item"), dict):
        items.append((int(d.get("output_index", len(items))), d["item"]))
    elif kind in ("response.completed", "response.incomplete"):
        final = dict(d.get("response") or {})
        if items: final["output"] = [it for _, it in sorted(items, key=lambda p: p[0])]
        return final                                    # 立刻返回，后续事件不再读
    elif kind == "response.failed":
        err = (d.get("response") or {}).get("error") or {}
        raise StreamFailure(err.get("code"), json.dumps({"error": err}))
    elif kind == "error":
        raise StreamFailure(d.get("code") or (d.get("error") or {}).get("code"), data)
raise StreamInterrupted("the stream ended before response.completed")     # L121
```

要点：
- **只有** `response.output_item.done` 贡献 output item（增量 delta 一律丢弃）；最终事件的 `output` 仅在 `items` 非空时覆盖。
- `output_index` 缺失时用当前 `len(items)`；排序是稳定排序。
- `event:` 字段与 `d["type"]` 都是 kind 来源，`d["type"]` 优先。

---

## 5. `check_json_reply(data, complete)` — L124-136（HTTP 200 但 body 是失败/半截）

```python
if not isinstance(data, dict):
    raise StreamInterrupted(f"the API returned {type(data).__name__} instead of a response object")   # L130
if data.get("error"):
    err = data["error"] if isinstance(data["error"], dict) else {"message": str(data["error"])}
    raise StreamFailure(err.get("code") or err.get("type"), json.dumps({"error": err}))
if not complete(data):
    raise StreamInterrupted("the API returned an unfinished response: " + json.dumps(data)[:500])      # L135
return data
```
`type(data).__name__` 在 Rust 里没有对应物 → 用固定标签（`list`→`array`、`str`→`string` 等）或直接写 `"the API returned a non-object instead of a response object"`；**若要求逐字一致，需自己实现一个小函数映射 JSON 顶层类型名**。
`json.dumps(data)[:500]` 是 Python 默认分隔符（`, ` 和 `: `），非紧凑。

---

## 6. 共享工具函数

### 6.1 `_retry_after(headers) -> float|None` — L147-160
```
raw = headers.get("Retry-After")；若无则 headers.get("retry-after")；都无 → None
try: seconds = float(raw)
except: try: seconds = parsedate_to_datetime(str(raw)).timestamp() - time.time()
        except (TypeError, ValueError, OverflowError): return None
return max(0.0, seconds) if isfinite(seconds) else None
```
`headers` 可以是 `email.message.Message`（urllib）或 dict；**大小写两种查法都要有**（L149-150 两个不同大小写）。Rust 用 `HeaderMap`，`get` 本身大小写不敏感，一次即可，但 `parsedate_to_datetime` 的 HTTP-date 解析必须支持（`RFC 1123`/`RFC 850`/`asctime`）。

### 6.2 `response_timeout(agent) -> float` — L163-165
```python
value = agent.cfg.get("stream_idle_timeout_ms")
return max(0.001, float(300000 if value is None else value) / 1000)
```
默认 **300_000 ms → 300.0 s**；下限 1 ms。

### 6.3 `_data_url(url) -> (media_type, base64) | None` — L168-173
```
if not url.startswith("data:") or ";base64," not in url: return None
head, data = url[5:].split(";base64,", 1)
return head, data
```
`head` 保留形如 `image/png`；注意 `data:image/png;base64,AAA` → (`"image/png"`, `"AAA"`)。**只支持 base64，不支持 `;charset=`**（那会被算进 media_type）。

### 6.4 `_text(parts) -> str` — L176-179
```python
if isinstance(parts, str): return parts
return "".join(p.get("text","") for p in parts or [] if isinstance(p,dict) and p.get("type") in ("text","output_text"))
```
**注意只认 `text` / `output_text`，不认 `input_text`**。`_plain()`（L1389）则认 `text/input_text/output_text` —— 两者不同，别合并。

### 6.5 `deployment(model, accounts) -> str` — L1033-1042
```python
for prefix, account in (accounts or {}).items():        # dict 迭代顺序
    if prefix and account and name.startswith(prefix) and len(name) > len(prefix):
        return f"{prefix.rstrip('-')}/{name[len(prefix):]}@{account}"
return name
```
例：`accounts={"gw-":"team-a"}`，`gw-gpt-6-astra` → `gw/gpt-6-astra@team-a`。**取第一个命中的前缀**（Python dict 保插入序，Rust 需 `IndexMap` 或保留 JSON 顺序）。

### 6.6 `claude_name(model) -> str` — L1026-1030
```python
i = name.find("claude-")
return name[i:] if i >= 0 else name
```
`my-gateway-claude-opus-5-5` → `claude-opus-5-5`。

### 6.7 `takes_system(model) -> bool` — L1045-1049
```python
name = claude_name(model).lower()
return name.startswith(SYSTEM_MESSAGES) or bool(re.match(r"^claude-(?:opus|sonnet|haiku|fable)-(?:[6-9]|\d{2,})", name))
```

### 6.8 `api_key(env_name) -> str|None` — L1586-1597
```
env_name 为空 → None
os.environ[env_name] 存在且非空 → 返回
否则 _auth.Store().api_keys().get(env_name)；异常（无 home）→ None
```
Rust 侧：环境变量 → auth.json 的 `api_keys[env_name]`。

---

## 7. `_post` — L591-612（HTTP 传输层，两个 HTTP provider 共用）

```python
req = urllib.request.Request(url, data=json.dumps(body).encode("utf-8"), method="POST", headers=headers)
try:
  with _SocketTracker(agent) as tracker:
    with _abortable_opener(tracker).open(req, timeout=response_timeout(agent)) as resp:
        agent._response_started = True
        agent._resp = resp
        try:
            ctype = resp.headers.get("Content-Type") or ""
            if "event-stream" in ctype or (body.get("stream") and "json" not in ctype):
                try: return read_stream(resp)
                except StreamFailure as exc:
                    if exc.retry_after is None: exc.retry_after = _retry_after(resp.headers)
                    raise
            return json.loads(resp.read().decode("utf-8"))
        finally: agent._resp = None
except urllib.error.HTTPError as exc:
    raise HTTPStatusError(exc.code, exc.read().decode("utf-8","replace"), _retry_after(exc.headers)) from None
```

关键判定（Rust 必须一模一样）：
- **流式判定**：`Content-Type` 含 `event-stream` **或**（请求体 `stream` 为真 **且** `Content-Type` 不含 `json`）。即：服务端返回 `application/json` 时即使请求了 stream 也走 JSON 分支（很多兼容服务如此）。
- 请求体 JSON 序列化用 `json.dumps` 默认分隔符（`, ` / `: `），**不是紧凑格式** —— calltrace 的 `sha` 是 `json.dumps(sent)`（默认分隔符，L101），两者一致。
- `json.dumps` 默认 `ensure_ascii=True`：**非 ASCII 会被转成 `\uXXXX`**。这一点对 calltrace 的 sha 和 body 字节都有影响（§9，边界条件）。
- HTTP 错误 body 用 `decode("utf-8","replace")`（替换字符不报错）。
- `Content-Type` 缺失时按 stream 分支：`body.get("stream")` 真 → 流。

### 7.1 取消机制（Rust 里基本等价于 abort）
- `_SocketTracker`（L483-518）：记录所有 socket；`track(sock)` 在 abort 已触发或 `agent._cancel.is_set()` 时直接 `_abort_socket(sock)` 并 `raise OSError("cancelled")`。
- `_abort_socket`（L470-480）：`sock.shutdown(SHUT_RDWR)`，失败再 `close()`，均吞 OSError。
- `__enter__` 用 `agent._set_abort(self.abort)` 注册，`__exit__` 注销为 None。
- `_abortable_opener`（L521-548）：自定义 `HTTPConnection/HTTPSConnection.connect`，把 `_create_connection` 包一层以便 track；HTTPS 建链后再 track `self.sock`。
- `_TrackedNetStream` / `_hook_httpx_sockets`（L551-588）：给 Anthropic SDK 的 httpx 网络层打补丁，让 TLS 升级后的裸 socket 也被 track。Rust 侧：reqwest/hyper 用 `AbortHandle`/`CancellationToken` 直接取消，无需这层补丁。

---

## 8. 四类 provider

### 8.A `Responses` — L186-459（OpenAI Responses API，也是 ChatGPT 登录路由）

| 项 | 值 |
|---|---|
| `name` | `"openai-responses"` |
| `api_base` 默认 | `"https://api.openai.com/v1"` (L190) |
| `api_key_env` | `"OPENAI_API_KEY"` |
| `image_part`（填 prompt 模板） | `"an input_image part"` |
| URL | `str(cfg["api_base"]).rstrip("/") + "/responses"` (L314) |
| 请求头 | `Content-Type: application/json`；`Authorization: Bearer {token}`（token 存在时）；`session_id: {str(uuid.UUID(agent.meta["session_id"]))}`（当 `prompt_cache_key` 开，默认开）(L307-313) |

**注意 `session_id` 头名是小写下划线形式**（不是 `X-Session-Id`，也不是 `OpenAI-Beta`）。`uuid.UUID(...)` 会把传进来的字符串**规范化**（去大括号、加连字符、转小写）；非法字符串直接抛 `ValueError` —— Rust 侧需要做同样的 UUID 解析并在非法时报错，而不是原样发送。

#### 8.A.1 `body(agent, plan) -> dict` — L284-302
```python
items = [{k:v for k,v in it.items() if k != "id"} if it.get("type") in UNSENT_ID and "id" in it else it
         for it in self.sendable(agent.items)]
```
即：`message` / `reasoning` / `function_call` 三类 item 发出前**剥掉 `id`**（L275 注释：`store=false` 下上游连接池会拒绝别的连接签发的 id）。

请求体（字段顺序即插入顺序，照抄）：
```jsonc
{
  "model": deployment(cfg["model"], cfg.get("accounts")),
  "instructions": agent.prompt,
  "input": items,
  "tools": agent.tools,
  "parallel_tool_calls": bool(cfg.get("parallel_tool_calls", True)),
  "reasoning": {"effort": cfg.get("reasoning_effort") or "medium"},
  "store": false,
  "include": ["reasoning.encrypted_content"],
  "stream": bool(cfg.get("stream", True)) or plan      // plan = (kind == "chatgpt")，ChatGPT 登录必须流式
}
// 条件追加：
if cfg.get("reasoning_summary"): body["reasoning"]["summary"] = cfg["reasoning_summary"]
if cfg.get("prompt_cache_key", True): body["prompt_cache_key"] = agent.meta["session_id"]   // 原始字符串，非 UUID 规范化形式
if cfg.get("max_output_tokens") and not plan: body["max_output_tokens"] = int(...)
```
`prompt_cache_key` 用**原始** session_id，而 header 用**规范化 UUID** —— 两者不同，别合并。

#### 8.A.2 `sendable(items)` — L277-282
过滤掉 `type == "reasoning"` 且**没有** `encrypted_content` 的 item（这种 item 在 `store=false` 下永远验证失败）。transcript 里保留。

#### 8.A.3 `send(agent, token, kind)` — L304-334
1. `body = self.body(agent, kind == "chatgpt")`
2. 组 headers（见上）
3. `url = ... + "/responses"`
4. `agent.sending(body, "input")` —— calltrace 的列表字段名是 `"input"`
5. `if self.steerable(agent):` → 走 `send_ws`（§8.D），捕获：
   - `ws.HandshakeError`：`status in (401,429) or status >= 500` → 转成 `HTTPStatusError(status, body, _retry_after(headers))`；其余 → `agent.fallback_http(f"WebSocket mode refused (HTTP {status}).")` 继续走 HTTP
   - `(ws.Closed, OSError, TimeoutError)`：先 `agent._check_cancel()`，再 `agent.fallback_http(f"WebSocket connection failed ({exc}).")`
6. `agent._last_transport = "http"`；`agent._response_started = False`
7. `out = _post(agent, url, headers, body, lambda resp: read_stream(resp, agent._on_stream))`
8. `return check_json_reply(out, lambda d: d.get("status") in ("completed","incomplete") and isinstance(d.get("output", []), list))`

#### 8.A.4 `steerable(agent)` — L337-350
```python
setting = cfg.get("mid_turn_steering", "auto")
if setting in (False,"off") or not agent.steerable or agent._ws_off: return False
if setting in (True,"on"): return True
host = urlparse(cfg["api_base"]).hostname
slug = str(cfg["model"]).split("/")[-1].lower()       # 只看最后一段，且不去 "@"（注意与 _chat_target 不同）
return host == "api.openai.com" and bool(re.match(r"gpt-(?:[6-9]|\d{2,})(?:[.\-]|$)", slug))
```
注意 `setting` 判定用 `in (False,"off")` —— Python 里 `False == 0`，所以 `0` 也算 off。

#### 8.A.5 `digest(resp, keep_reasoning=True)` — L224-244
返回 `(kept_items, calls, text)`。
```python
for it in resp["output"]:
  t = it["type"]
  - "reasoning": 若 keep_reasoning and it.get("encrypted_content")
        → kept.append({k: it[k] for k in ("type","id","summary","encrypted_content","content") if k in it})
        否则丢弃
  - "message" 且 role == "user": 原样 kept.append(it)            # 用户中途插话
  - "message"(其他): kept.append({"type":"message","role": it.get("role","assistant"),"id": it.get("id"),
                                  "content": it.get("content", [])}); text += _text(content)
  - "function_call": kept.append({k: it[k] for k in ("type","id","call_id","name","arguments") if k in it})
  - 其他: 原样 kept.append(it)
calls = [{"call_id":..,"name":..,"arguments": it.get("arguments") or "{}"} for it in output if type=="function_call"]
```
坑：`{"id": it.get("id")}` 会写入 `id: None`（不是省略）；而 reasoning/function_call 用 `if k in it` 过滤。Rust 侧注意 `null` 与缺失的区别。

#### 8.A.6 其他方法
- `user(parts)` L194：`{"type":"message","role":"user","content":parts}`（parts 是 Responses part 原样）
- `note(text)` L197：`{"type":"message","role":"developer","content":[{"type":"input_text","text":text}]}`
- `add_note` L200：`agent.items.append(self.note(text))`
- `tool_result(call_id, output)` L221：`{"type":"function_call_output","call_id":..,"output":..}`
- `pair_calls(items, text)` L203-219：给没有 output 的 `function_call` 补 `{"type":"function_call_output","call_id":c,"output":text}`，**插在**该 call 所在连续段的末尾（遇到非 `function_call`/`function_call_output` 的 item 前 flush）；用哨兵 `{}` 收尾 flush；返回新增条数；原地改 `items`。
- `open_calls(items)` L246-248：`function_call` 且 call_id 不在 `function_call_output` 的 call_id 集合中。
- `strip_images(items)` L250-264：把 `content` 里 `type=="input_image"` 的 part 换成 `{"type":"input_text","text":IMAGE_REMOVED}`，返回替换数。**只处理 `content` 是 list 的 item**。
- `strip_reasoning(items)` L266-270：删掉所有 `type=="reasoning"` 的 item，返回删除数。

### 8.B `Chat` — L756-1012（OpenAI 兼容 Chat Completions）

| 项 | 值 |
|---|---|
| `name` | `"openai-chat"` |
| `api_base` 默认 | `""`（无默认，必须配置）(L761) |
| `api_key_env` | `"OPENAI_API_KEY"` |
| `image_part` | `"an image_url part"` |
| URL | `str(cfg["api_base"]).rstrip("/") + "/chat/completions"` (L890) |
| 请求头 | `Content-Type: application/json`；`Authorization: Bearer {token}`；host 含 `openrouter.ai` 时加 `x-session-id: {str(uuid.UUID(session_id))}` (L885-889) |

注意 Chat 用 `x-session-id`（连字符），Responses 用 `session_id`（下划线）—— 不同。

#### 8.B.1 目标解析 `_chat_target(api_base, model)` — L624-628
```python
host = (urlparse(str(api_base or "")).hostname or "").lower()
raw  = str(model or "").lower()
slug = raw.rsplit("/", 1)[-1].split("@", 1)[0]     # 去 provider 前缀和 @account
return host, raw, slug
```

#### 8.B.2 是否回传 reasoning `_chat_sends_reasoning(setting, host, slug, items)` — L631-645
```python
interleaved = any(host.endswith(h) for h in _INTERLEAVED_HOSTS) \
              or bool(_INTERLEAVED_RE.match(slug)) \
              or any(isinstance(i,dict) and i.get("reasoning_details") for i in items)
fill_empty = any(host.endswith(h) for h in ("deepseek.com","moonshot.ai","moonshot.cn","kimi.ai","kimi.com","bigmodel.cn","z.ai")) \
             or bool(re.match(r"^(?:deepseek-(?:reasoner|r\d|v[4-9])|kimi-k[2-9]|glm-)", slug))
if setting in (True,"on","true","always"): return True, fill_empty
if setting in (False,"off","false","never"): return False, False
return interleaved or "openrouter.ai" in host, fill_empty
```
默认 `setting = cfg.get("send_reasoning", "auto")`（L842）。
`fill_empty` 的 host 列表**比 interleaved 少** `minimax/aliyuncs/qwencloud` —— 刻意如此。

#### 8.B.3 推理强度字段 `_chat_effort(effort, host, slug)` — L648-705
`effort` 为空 → `{}`。`eff = str(effort)`；`off = eff in ("none","off")`。按下表**顺序**判断，命中即返回：

| 条件 | 返回 |
|---|---|
| `"openrouter.ai" in host` | `{"reasoning":{"effort": "none" if off else eff}}` |
| `host.endswith(".mistral.ai")` 且 `slug.startswith("deepseek-v4")` | off→`{"reasoning_effort":"none"}`，否则 `{"reasoning_effort":eff}`（托管 DeepSeek 用 Mistral 字段） |
| `host.endswith("deepseek.com")` 或 `slug.startswith(("deepseek-reasoner","deepseek-v3.2","deepseek-v4"))` | off→`{"thinking":{"type":"disabled"}}`；否则 `{"thinking":{"type":"enabled"}}`，且若 `slug.startswith(("deepseek-v4","deepseek-flash"))` 再加 `"reasoning_effort": eff` |
| moonshot/kimi host 或 `slug.startswith(("kimi-k2","kimi-k3"))` | kimi-k3: off→`{}` else `{"reasoning_effort":eff}`；kimi-k2.7: `{"thinking":{"type":"enabled"}}`（忽略 off）；kimi-k2.5/k2.6: `{"thinking":{"type":"disabled" if off else "enabled"}}`；其他 `{}` |
| bigmodel.cn/z.ai host 或 `slug.startswith(("glm-4.5","glm-4.6","glm-4.7","glm-5"))` | glm-5.3: off→`{"thinking":{"type":"enabled"}}`，else `{"thinking":{"type":"enabled"},"reasoning_effort":eff}`；其他 `{"thinking":{"type":"disabled" if off else "enabled"}}` |
| `slug == "minimax-m4"` 且 host 是 MiniMax | eff ∈ {low,medium,high,xhigh,max} → `{"reasoning_effort":eff}`，否则 `{}` |
| minimax host 或 `slug.startswith(("minimax-m2","minimax-m3"))` | m3.1: `{}`；m3: `{"thinking":{"type":"disabled" if off else "adaptive"}}`；m2.x: `{}` |
| `host.endswith(("aliyuncs.com","qwencloud.com"))` | off→`{"enable_thinking": false}`；else `{"enable_thinking": true}`，且 `slug.startswith(("qwen3.8","qwen4"))` 时加 `"reasoning_effort": eff` |
| `host.endswith("mistral.ai")` 或 `slug.startswith(("mistral-large-4","mistral-medium-26","mistral-medium-3"))` | large-4: off→`{}` else `{"reasoning_effort":eff}`；medium-26/medium-3: `{"reasoning_effort":"none" if off else eff}`；其他 `{}` |
| `host.endswith("groq.com")` 且 `slug.startswith(("gpt-oss","qwen3"))` | off→ qwen3 时 `{"reasoning_effort":"none"}` 否则 `{}`；else `{"reasoning_effort":eff}` |
| `"generativelanguage.googleapis.com" in host` 或 `slug.startswith(("gemini-2.5","gemini-3","gemini-4","o1","o3","o4","gpt-5","gpt-6","grok-3-mini","grok-4","qwen3","qwen4"))` | off 且 host 是 generativelanguage → `{}`；else `{"reasoning_effort": eff}` |
| 都不命中 | `{}` |

注意 glm-5.3 的 off 分支是**故意**也返回 enabled（该模型关不掉思考），L672-674。

#### 8.B.4 Mistral id 改写 `_mistral_id(raw, mapping)` — L708-719
```
已有映射 → 返回
clean = 只留 isalnum 字符
digest = sha256(s).hexdigest()
cand = clean[:9] if len(clean)>=9 else (clean+digest)[:9]；若空 → "call00001"
while cand in mapping.values(): cand = sha256((cand+"x")).hexdigest()[:9]
mapping[s] = cand
```
`isalnum()` 是 Unicode 感知的（中文也算 alnum）。Rust 用 `char::is_alphanumeric()` 一致。

#### 8.B.5 流式 reasoning_details 合并 `_merge_stream_list(acc, incoming)` — L722-738
```
非 list → return
逐 item（非 dict 跳过）：
  idx = item["index"]；若 idx 是 int 且 0<=idx<len(acc) 且 acc[idx]["type"] == item["type"]：
     对每个 (k,v):
        k in ("text","summary","data","signature") 且 v 是 str → cur[k] = str(cur.get(k) or "") + v
        否则 v 不为 None → cur[k] = v
  否则 acc.append(dict(item))
```
注意 `"type"` 本身也会被覆盖（走 else 分支）。

#### 8.B.6 OpenRouter 的 Anthropic 缓存标记 `_chat_mark_anthropic_cache(messages)` — L741-753
```python
out = [dict(m) for m in messages]            # 浅拷贝
targets = [0] + ([len(out)-1] if len(out) > 1 else [])
for idx in targets:
    c = out[idx]["content"]
    若 str 且非空 → content = [{"type":"text","text":c,"cache_control":{"type":"ephemeral"}}]
    若 list 且非空且最后一块 dict 且无 cache_control → 给最后一块加 cache_control
```
注意 targets 是**第 0 条和最后一条**（若只有一条则只标第 0 条）。

#### 8.B.7 `body(agent)` — L839-879
1. `host, raw, slug = _chat_target(...)`
2. `send_reasoning, fill_empty = _chat_sends_reasoning(cfg.get("send_reasoning","auto"), host, slug, agent.items)`
3. `mistral = host.endswith("mistral.ai") or slug.startswith(_MISTRAL_MODELS)`
4. `messages = [{"role":"system","content":agent.prompt}]` ← **system 一定在最前**，`agent.items` 里不含 system
5. 逐 item：
   - `role == "assistant"`：
     - `m = dict(it)`（send_reasoning）否则剔除 `reasoning_content/reasoning/reasoning_details`
     - `has_reasoning = bool(m.get("reasoning_content") or m.get("reasoning") or m.get("reasoning_details"))`
     - 若 `not m.get("content") and not m.get("tool_calls") and not (send_reasoning and has_reasoning)` → **跳过该条**（被截断的空回复，多数 API 会拒）
     - `m["content"] is None` → 置 `""`（网关拒绝 null content）
     - 若 `send_reasoning and fill_empty and m.get("tool_calls") and "reasoning_content" not in m` → `m["reasoning_content"] = str(m.get("reasoning") or "")`
     - 若 `mistral and m.get("tool_calls")` → 用 `_mistral_id` 重写每个 `tool_calls[i]["id"]`（同一 `id_map`）
     - append
   - `role == "tool" and mistral` → append `{**it, "tool_call_id": _mistral_id(...)}`
   - 否则：若 `mistral and role=="user" and messages[-1]["role"]=="tool"` → 先插 `{"role":"assistant","content":"Done."}`（字符串 `"Done."` 精确）；再 append
6. 若 `"openrouter.ai" in host and ("anthropic/" in raw or slug.startswith("claude-"))` → `messages = _chat_mark_anthropic_cache(messages)`
7. `stream = bool(cfg.get("stream", True))`
8. body 字段顺序：
```jsonc
{"model": deployment(...), "messages": messages, "tools": self.tools(agent.tools), "stream": stream}
```
9. `if stream and not agent._no_stream_options: body["stream_options"] = {"include_usage": True}`
10. `if cfg.get("max_output_tokens"): key = "max_completion_tokens" if slug.startswith(("o1","o3","o4","gpt-5","gpt-6")) else "max_tokens"; body[key] = int(...)`
11. `body.update(_chat_effort(cfg.get("reasoning_effort"), host, slug))`
12. `body.update(cfg.get("request_extra") or {})` —— **用户显式字段最后覆盖一切**

#### 8.B.8 `send(agent, token, kind)` — L881-907
1. 无 `api_base` → `HTTPStatusError(400, json.dumps({"error":{"message":"openai-chat needs api_base, e.g. https://openrouter.ai/api/v1"}}))`（原文 L883-884，`json.dumps` 默认分隔符，故实际是 `{"error": {"message": "openai-chat needs api_base, e.g. https://openrouter.ai/api/v1"}}`）
2. headers：`Content-Type`、可选 `Authorization`、openrouter 时 `x-session-id`
3. `url = api_base.rstrip("/") + "/chat/completions"`
4. `body = self.body(agent)`；`agent.sending(body, "messages")`
5. `_post(..., lambda resp: self.read_stream(resp, agent))`
6. **失败重试一次**：捕获 `HTTPStatusError`；若 `status == 400 and "stream_options" in body`（错误 **body 文本**里含 `stream_options`）且本次发送的 body 里有 `stream_options` → `agent._no_stream_options = True`，重建 body，再 `sending` + `_post` 一次；否则 re-raise。（注意判断用的是 `exc.body` 子串，不是请求体）
7. 若返回 `dict` 且含 `"output"` 与 `"usage"`（即 read_stream 装配的）→ 直接返回
8. 否则 `return self.from_json(check_json_reply(out, lambda d: bool(d.get("choices")) and isinstance((d["choices"][0] or {}).get("message"), dict) and (d["choices"][0] or {}).get("finish_reason") is not None))`

#### 8.B.9 `from_json(data)` — L909-923
```python
choice = (data.get("choices") or [{}])[0]
msg = choice.get("message") or {}
out = {"role":"assistant", "content": msg.get("content") or ""}
if msg.get("tool_calls"): out["tool_calls"] = msg["tool_calls"]          # 原样，不洗
if msg.get("reasoning_content") or msg.get("reasoning"):
    out["reasoning_content"] = msg.get("reasoning_content") or msg.get("reasoning")
if msg.get("reasoning_details"): out["reasoning_details"] = msg["reasoning_details"]
return {"output": out, "usage": self.usage(data.get("usage") or {}), "model": data.get("model"),
        "status": "incomplete" if choice.get("finish_reason") == "length" else "completed",
        "refusal": {"type":"refusal"} if msg.get("refusal") or choice.get("finish_reason")=="content_filter" else None,
        "incomplete_details": {"reason":"length"} if choice.get("finish_reason")=="length" else None}
```

#### 8.B.10 `usage(u)` 静态 — L925-939（字段命名差异集中地）
```python
details = u.get("prompt_tokens_details") or {}
cached  = int(details.get("cached_tokens") or u.get("prompt_cache_hit_tokens") or 0)
written = int(details.get("cache_write_tokens") or 0)
{
 "input_tokens": int(u.get("prompt_tokens") or 0),
 "input_tokens_details": {"cached_tokens": cached, "cache_write_tokens": written},
 "output_tokens": int(u.get("completion_tokens") or 0),
 "output_tokens_details": {"reasoning_tokens": int((u.get("completion_tokens_details") or {}).get("reasoning_tokens") or 0)}
}
if isinstance(u.get("cost"), (int,float)): out["cost_usd"] = float(u["cost"])   # OpenRouter
```
`or` 链意味着 **0 与缺失同义**；`int()` 会接受 float。

#### 8.B.11 `read_stream(lines, agent)` — L941-1012（Chat 流式状态机）

局部状态：`content=""`, `reasoning=""`, `model=None`, `finish=None`, `reasoning_details=[]`, `calls: dict[int, dict]`, `usage={}`, `done=False`, `started_reasoning=False`, `refused=False`。

循环：
```
for _event, data in iter_sse(lines):
    if data.strip() == "[DONE]": done = True; break
    chunk = json.loads(data)                 # 失败 → continue
    if chunk.get("error"):
        err = chunk["error"] if dict else {"message": str(chunk["error"])}
        raise StreamFailure(err.get("code") or err.get("type"), json.dumps({"error": err}))
    model = chunk.get("model") or model
    if chunk.get("usage"): usage = chunk["usage"]        # 整块替换，不合并
    for choice in chunk.get("choices") or []:
        delta = choice.get("delta") or {}
        refused = refused or bool(delta.get("refusal"))
        if delta.get("reasoning_details"): _merge_stream_list(reasoning_details, delta["reasoning_details"])
        if delta.get("reasoning_content") or delta.get("reasoning"):
            piece = delta.get("reasoning_content") or delta.get("reasoning")
            if isinstance(piece, str):
                if not started_reasoning:
                    started_reasoning = True
                    agent._on_stream("response.reasoning_summary_part.added", {})
                reasoning += piece
                agent._on_stream("response.reasoning_summary_text.delta", {"delta": piece})
        if delta.get("content"):
            content += delta["content"]
            agent._on_stream("response.output_text.delta", {"delta": delta["content"]})
        for tc in delta.get("tool_calls") or []:
            slot = calls.setdefault(int(tc.get("index", len(calls))),
                      {"id": None, "type": "function", "function": {"name": "", "arguments": ""}})
            slot["id"] = tc.get("id") or slot["id"]
            fn = tc.get("function") or {}
            slot["function"]["name"]      += fn.get("name") or ""
            slot["function"]["arguments"] += fn.get("arguments") or ""
            for k,v in tc.items():
                if k not in ("index","id","type","function") and v is not None:
                    if isinstance(v, dict) and isinstance(slot.get(k), dict): slot[k] = {**slot[k], **v}
                    else: slot[k] = v                      # 例如 Gemini 的 extra_content.google.thought_signature
        finish = choice.get("finish_reason") or finish
```

收尾：
```
if not done and finish is None: raise StreamInterrupted("the stream ended before its final chunk")   # L995
if started_reasoning: agent._on_stream("response.reasoning_summary_part.done", {})
agent._on_stream("response.output_item.done", {})
agent._on_stream("response.completed", {})
msg = {"role":"assistant", "content": content or ("" if calls else None)}     # 无文本且无调用 → null
if calls:
    msg["tool_calls"] = [calls[i] for i in sorted(calls)]
    for n,c in enumerate(msg["tool_calls"]): c["id"] = c["id"] or f"call_{n}"   # 0-based
if reasoning: msg["reasoning_content"] = reasoning
if reasoning_details: msg["reasoning_details"] = reasoning_details
return {"output": msg, "usage": self.usage(usage), "model": model,
        "status": "incomplete" if finish=="length" else "completed",
        "refusal": {"type":"refusal"} if refused or finish=="content_filter" else None,
        "incomplete_details": {"reason":"length"} if finish=="length" else None}
```

坑：
- **`_on_stream` 的三个"收尾"事件在非流式路径不会发**，只在流式路径发。
- 未收到 `[DONE]` 但拿到 `finish_reason` → **不报错**（与 Responses 的严格不同）。
- usage 可能整块缺失 → `usage()` 得到全 0 结构；需要区分"缺失"与"全 0"的话必须在 Rust 侧另存 `Option`。
- `reasoning_content` 与 `reasoning` 两个字段名都读，但**输出统一写 `reasoning_content`**。

### 8.C `Anthropic` — L1068-1363（Messages API，官方 SDK）

| 项 | 值 |
|---|---|
| `name` | `"anthropic"` |
| `api_base` 默认 | `"https://api.anthropic.com"` |
| `api_key_env` | `"ANTHROPIC_API_KEY"` |
| `image_part` | `"an image block"` |
| 鉴权 | SDK 自己发 `x-api-key: {token}` + `anthropic-version`；base_url 由 `anthropic_client()` 传入 |
| endpoint | `client.beta.messages.stream(...)` → SDK 走 `POST {base_url}/v1/messages?beta=true`，并带对应 beta 头 |

Rust 侧要复现的正是 **beta 路径 + `?beta=true`**：如果不带 beta 查询参数，SDK 的 beta 命名空间行为（adaptive thinking / cache_control / output_config）可能被拒。

#### 8.C.1 `anthropic_client(api_key, base_url, max_retries=0, timeout=300)` — L1056-1065
```python
import anthropic
kwargs = {"api_key":api_key, "base_url":base_url, "max_retries":max_retries, "timeout":timeout}
if urlsplit(base_url).hostname in ("127.0.0.1","localhost","::1"):
    kwargs["http_client"] = anthropic.DefaultHttpxClient(
        mounts={"all://127.0.0.1": None, "all://localhost": None, "all://[::1]": None})
return anthropic.Anthropic(**kwargs)
```
`max_retries=0` 是**默认值**（重试由 agent 层做）；`timeout` 由 `response_timeout(agent)` 传（L1281）。
回环地址禁用代理（httpx `mounts=None` = 不走代理）。

#### 8.C.2 `params(agent)` — L1243-1269
```python
model = cfg["model"]
old = claude_name(model).startswith(NO_ADAPTIVE_THINKING)
max_tokens = int(cfg.get("max_output_tokens") or (64000 if old else MAX_TOKENS))   # 64000 / 128000
messages = self.materialize_images(self.joined_results(self.sendable(agent.items)),
                                   cfg.get("workdir") or "/app")
system = takes_system(model)
# system 消息不合规时降级成 user（transcript 不改）：
messages = [dict(m, role="user")
            if m.get("role")=="system" and not (system and (i+1==len(messages) or messages[i+1].get("role")=="assistant"))
            else m
            for i, m in enumerate(messages)]
params = {"model": deployment(model, cfg.get("accounts")), "max_tokens": max_tokens,
          "system": agent.prompt, "messages": messages,
          "tools": self.tools(agent.tools), "cache_control": {"type": "ephemeral"}}
if not old and str(cfg.get("reasoning_effort") or "medium") in ("none", "off"):
    params["thinking"] = {"type": "disabled"}          # Claude 没有 none 档：直接关思考
elif not old:
    thinking = {"type": "adaptive"}
    if cfg.get("reasoning_summary"): thinking["display"] = "summarized"
    params["thinking"] = thinking
    params["output_config"] = {"effort": str(cfg.get("reasoning_effort") or "medium")}
if not cfg.get("parallel_tool_calls", True):
    params["tool_choice"] = {"type": "auto", "disable_parallel_tool_use": True}
```
注意 `cache_control` 在**顶层**（自动断点），与消息块内的 `cache_control` 是两回事。

#### 8.C.3 `cache_points(ends, messages)` 静态 — L1123-1151
```python
def cacheable(m):
    c = m.get("content")
    if m.get("role") not in ("user","assistant") or not isinstance(c,list) or not c: return False
    last = c[-1]
    return isinstance(last,dict) and last.get("type") not in ("thinking","redacted_thinking") \
           and not (last.get("type")=="text" and not last.get("text")) and "cache_control" not in last
used = 已存在的 cache_control 块数
points = []
for end in sorted(set(ends), reverse=True):
    if len(points) >= CACHE_BREAKPOINTS - 1 - used: break      # 4-1-used
    i = min(end-1, len(messages)-2)                            # 最后一条留给自动断点
    while i >= 0 and not cacheable(messages[i]): i -= 1
    if i >= 0 and i not in points: points.append(i)
return sorted(points)
```
`ends` 是 `agent.request_ends`（最近 3 次请求的 message 数）。最多标 `3 - used` 个显式断点。

#### 8.C.4 `send(agent, token, kind)` — L1271-1338
1. `import anthropic` 失败 → `HTTPStatusError(400, json.dumps({"error":{"message":"the Anthropic provider needs the anthropic package: pip install anthropic"}}))`
2. 无 token → `HTTPStatusError(401, json.dumps({"error":{"type":"authentication_error","message": f"set {cfg.get('api_key_env') or self.api_key_env}"}}))` → 消息形如 `set ANTHROPIC_API_KEY`
3. `client = anthropic_client(token, str(cfg.get("api_base") or self.api_base), timeout=response_timeout(agent))`
4. `params = self.params(agent)`
5. `points = self.cache_points(agent.request_ends, params["messages"])`
6. `agent.sending(params, "messages", points)` ← calltrace 记录**未打点**的 messages，断点单列
7. `wire = {**params, "messages": mark_cache_points(params["messages"], points)} if points else params`
8. `with client.beta.messages.stream(**wire) as stream:` → `_response_started=True`；`_resp=stream`；`for event in stream: self.relay(agent, event, kinds)`；`msg = stream.get_final_message()`
9. 异常映射：
   - `anthropic.APIStatusError` → `body = json.dumps(exc.body) if isinstance(exc.body,(dict,list)) else str(exc.body or exc.message)`；`HTTPStatusError(exc.status_code, body, _retry_after(exc.response.headers))`
   - `anthropic.APITimeoutError` → `agent._check_cancel()`；`TimeoutError("the Anthropic API timed out")`
   - `anthropic.APIConnectionError` → `agent._check_cancel()`；`ConnectionError(f"Anthropic API connection failed: {exc}{cause}")`，`cause = f" ({exc.__cause__})"` 若有 `__cause__`
   - 其他 `Exception` → `agent._check_cancel()` 后原样抛
   - `finally: client.close()`（吞异常）
10. `data = msg.to_dict()`
11. **无 `stop_reason`** → `agent._check_cancel()`；`raise StreamInterrupted("the stream ended before message_stop (no stop_reason)")`（注释 L1318-1321 说明 SDK 会把截断流装配成无 stop_reason 的 message）
12. `agent.request_ends = (agent.request_ends + [len(params["messages"])])[-3:]`
13. usage 映射：
```python
u = data.get("usage") or {}
read, written = int(u.get("cache_read_input_tokens") or 0), int(u.get("cache_creation_input_tokens") or 0)
stop = data.get("stop_reason")
details = {"reason": stop, **({"stop_details": data["stop_details"]} if data.get("stop_details") else {})}
return {"output": data.get("content") or [], "model": data.get("model"), "stop_reason": stop,
        "status": "incomplete" if stop in ("max_tokens","model_context_window_exceeded") else "completed",
        "incomplete_details": details if stop in ("max_tokens","refusal","model_context_window_exceeded") else None,
        "refusal": (data.get("stop_details") or {"type":"refusal"}) if stop == "refusal" else None,
        "input_transformations": data.get("input_transformations"),
        "usage": {"input_tokens": int(u.get("input_tokens") or 0) + read + written,
                  "input_tokens_details": {"cached_tokens": read, "cache_write_tokens": written},
                  "output_tokens": int(u.get("output_tokens") or 0),
                  "output_tokens_details": {"reasoning_tokens": 0}}}      # 恒 0
```
**Anthropic 的 `input_tokens` 不含 cache 读写，必须相加**（与 Responses 的"已含"口径不同）。

#### 8.C.5 `relay(agent, event, kinds)` 静态 — L1340-1363（Anthropic 事件 → Responses 事件名）
`t = event.type`
| Anthropic 事件 | 动作 |
|---|---|
| `content_block_start` | `kinds[event.index] = event.content_block.type`；若 type=="thinking" → `_on_stream("response.reasoning_summary_part.added", {})` |
| `content_block_delta` | `delta.type=="text_delta"` → `("response.output_text.delta", {"delta": d.text})`；`"thinking_delta"` → `("response.reasoning_summary_text.delta", {"delta": d.thinking})`；其他 → **只** `agent._check_cancel()` |
| `content_block_stop` | kind=="thinking" → `("response.reasoning_summary_part.done", {})`；否则 `("response.output_item.done", {})` |
| `message_stop` | `("response.completed", {})` |
| 其他（如 `message_start`/`message_delta`/`ping`） | 只 `agent._check_cancel()` |

即：Anthropic 路径下"取消"靠**每个无意义事件都检查**来兜住（SDK 不提供中断点）。

#### 8.C.6 其他方法
- `user(parts)` L1077-1085：`input_image` 且 `_data_url(image_url)` 成功 → `{"type":"image","source":{"type":"base64","media_type":media,"data":data}}`；**否则（含非 data URL 的 http 图片）一律降级成 `{"type":"text","text": p.get("text","")}`**（图片被静默丢弃，不留 `_OTHER_URL_IMAGE` 提示）
- `note(text)` L1087-1089：`{"role":"user","content":[{"type":"text","text":text}]}`
- `add_note(agent, text)` L1091-1102：
  - `system = takes_system(cfg["model"])`；`last = items[-1] if items else {}`
  - `system and last.role=="system" and content 是 str` → `last["content"] += "\n" + text`（原地改）
  - `system and last.role=="user"` → append `{"role":"system","content":text}`
  - 否则 append `self.note(text)`
- `tool_result(call_id, output)` L1153：`{"role":"user","content":[{"type":"tool_result","tool_use_id":call_id,"content":output}]}`
- `pair_calls(items, text)` L1104-1121：对 assistant 中含 `tool_use`、且 id 在 missing 里的块，插入一条 `{"role":"user","content":[{"type":"tool_result","tool_use_id":t,"content":text,"is_error":True}]}`（**多个 tool_result 合并进同一条 user 消息，且 `is_error: True`**）；返回块数；`i` 的推进要照抄（插入后 `i += 1`，再 `i += 1`）
- `clean_block(block)` L1156-1158：删掉值为 `None` 的键（`thinking` 块的 `signature: null` 会被删）
- `digest(resp, keep_reasoning=True)` L1160-1171：
  ```python
  blocks = [clean_block(b) for b in resp["output"] if keep_reasoning or b.type not in ("thinking","redacted_thinking")]
  text = "".join(b["text"] for b in blocks if b.type=="text")
  cut = resp.get("stop_reason") in ("max_tokens","refusal")
  calls = [{"call_id": b.id, "name": b.name, "arguments": json.dumps(b.get("input")),
            "invalid": "the response was cut off before this call was complete; it was not run" if cut else None}
           for b in blocks if b.type=="tool_use"]
  return ([{"role":"assistant","content":blocks}] if blocks else []), calls, text
  ```
  `json.dumps(input)` 用默认分隔符；`arguments` 是**字符串**（Responses 风格）
- `open_calls(items)` L1173-1177：assistant 中含 `tool_use`、id 不在 user 消息里任何 `tool_result.tool_use_id` 集合中
- `strip_images(items)` L1179-1198：递归进 `tool_result.content`（list 时）把 `type=="image"` 换成 `{"type":"text","text":IMAGE_REMOVED}`
- `strip_reasoning(items)` L1200-1207：从 assistant 的 content 里删 `thinking`/`redacted_thinking` 块，返回删除块数
- `sendable(items)` L1209-1236：
  - 保留规则 `ok(b)`：`thinking` 需有 `signature`；`redacted_thinking` 需有 `data`；`text` 需有非空 `text`；其他 True
  - content 是 list 且过滤后为空 → **整条丢弃**；content 非 list 且假值（`""`/None）→ 丢弃
- `tools(specs)` L1238-1241：`{"name","description","input_schema": t["parameters"], "eager_input_streaming": True}`（`eager_input_streaming` 恒 True）

### 8.D WebSocket 模式（Responses 专用）— L352-459

触发：`Responses.steerable(agent)`（§8.A.4）。

**URL**：`ws_mod.WebSocket("ws" + url[len("http"):] if url.startswith("http") else url, headers, timeout=response_timeout(agent), on_socket=tracker.track)`（L362-363）
→ `https://api.openai.com/v1/responses` → `wss://api.openai.com/v1/responses`。

**请求**：
```python
request = {k: v for k, v in body.items() if k not in ("stream", "background")}
request["type"] = "response.create"
```
即去掉 `stream`，加 `type`（追加在**末尾**）。`agent._response_started = True`（L364，故意提前）。

state：`{"current": None, "pending": [], "accepted": [], "early": [], "open": True}`；`lock = threading.Lock()`（Rust: `Mutex`）。

`steer(text)`（另一线程调用，L378-385）：
- `not open` → False
- `current is None`（还没拿到 response id）→ 入 `early`，返回 True
- 否则 `send_steer(text)`：`ws.send_json({"type":"response.steer","previous_response_id": state["current"], "input": text})`，异常 → False（留在 inbox）；成功则 `pending.append(text)` → True

主循环（L396-449），逐条 `d = ws.recv_json()`：
- `Closed`/`OSError` → `raise StreamInterrupted(f"the WebSocket closed before the response finished ({exc})")`
- 非 dict → continue
- `kind = str(d.get("type") or "")`
- `response.steer.accepted`：`pending` 非空 → `accepted.append(pending.pop(0))`
- `response.steer.failed`：`pending` 非空 → `pending.pop(0)`（丢弃）
- 其他：
  - `response.created`：
    - 若 `current is not None`（续接）→ 对 `accepted` 里每条文本 `output.extend` 一个 `self.user([{"type":"input_text","text":t}])`，`consumed.extend(accepted)`，`accepted = []`
    - `current = (d.get("response") or {}).get("id")`
    - `early, state["early"] = state["early"], []`，逐条 `send_steer(text)`
    - `items, streaming = [], True`
  - `agent._on_stream(kind, d)`（**所有非 steer 事件都转发**）
  - `response.output_item.done` 且 `item` 是 dict → `items.append((int(d.get("output_index", len(items))), d["item"]))`
  - `response.completed` / `response.incomplete`：
    - `final = dict(d.get("response") or {})`；items 非空则按 index 排序写入 `final["output"]`
    - `output.extend(final.get("output") or [])`
    - `if last is not None: agent.account(last)`（前一条链的 response 单独计费）
    - `last, streaming = final, False`；`ended = True`
  - `response.failed` → `StreamFailure(err["code"], json.dumps({"error": err}))`
  - `error` → `StreamFailure(d.get("code") or d.error.code, json.dumps(d))`
- 收尾判定（L443-448）：
  ```
  if not streaming and (ended or kind.startswith("response.steer.")):
      calls = any(it.get("type")=="function_call" for it in last.get("output") or [])
      if calls or not (pending or accepted):
          current, open = None, False
          break
      # 否则：还有 steer 待答，或续接还没来 → 继续读
  ```
  ⚠ `last` 可能是 `None`（若在 completed 之前就进入此分支 —— 实际不会，因为 `streaming` 初始 True）。Rust 侧用 `Option` 并保持相同短路顺序。

finally：`open=False`；`agent._steer = None`；`agent._resp = None`；`ws.close()`。

返回：
```python
result = dict(last or {})
result["output"] = output
result["_steered"] = consumed        # 已进 transcript 的插话文本，agent 从 inbox 里删
return result
```
注释（L353-358）：以 tool call 结尾的 response 服务端不会续接，被 steer 的文本留在 inbox。

---


### 8.E `Copilot` — L1532-1578（0.1.3 新增，第 4 类 provider）

`Copilot(Chat)` 复用 Chat 的 transcript 形状（`role/tool_calls/tool`），但发送走进程内嵌的官方 SDK，
经 `runtime/copilot.py` / `copilot_bridge.py` 的桥协议：

- `send()` 只接受官方端点：`gateway`、自定义 `api_base`、`auth` 不是 auto/none、`request_extra`、
  `max_output_tokens` 任一存在 → `HTTPStatusError(400, "Copilot uses the official SDK sign-in; custom endpoints, authentication modes, request_extra and max_output_tokens are not supported.")`；
- body 是 `{"model","prompt","items","tools","effort"}`；`agent.sending(body,"items")`；`_last_transport="copilot-sdk"`；
- 桥的 `notify` 把 `{"event","data"}` 转成 `agent._on_stream`；
- `close()` 关闭桥；`credentials()` 对 Copilot 返回 `(None,"copilot")`；
- 登录/登出/状态/模型列表在 `freehand login copilot` / `logout copilot` / `status` / `models`，
  由 `copilot.invoke("login"/"logout"/"models")` 驱动，存 `$FREEHAND_HOME` 下的凭据（或用环境 token）。
- 流式事件仍是 `response.output_text.delta` / `reasoning_summary_*` / `output_item.done` / `completed`。
- 桥协议与取消：`agent._resp = bridge`，`cancel()` 通过桥的取消回调终止。

## 9. 格式转换（跨 API 切模型用）— L1369-1577

`convert(items, src, dst) -> list|None`（L1571-1577）：
```python
if src == dst and src in PROVIDERS: return items          # 同一格式原样返回（同一 list 引用）
to_resp   = {RESPONSES: identity, ANTHROPIC: to_responses, CHAT: chat_to_responses}.get(src)
from_resp = {RESPONSES: identity, ANTHROPIC: to_anthropic, CHAT: responses_to_chat}.get(dst)
return from_resp(to_resp(items)) if to_resp and from_resp else None    # 未知格式 → None
```
**路由是"折线"：src → Responses → dst**，不是成对转换。所有中间都走 Responses 表示。

### 9.1 `to_anthropic(items)`（Responses → Anthropic）— L1415-1448
```python
def push(role, blocks):
    if not blocks: return
    if role == "assistant" and out and out[-1]["role"] == "assistant": out[-1]["content"].extend(blocks)   # 合并相邻 assistant
    else: out.append({"role": role, "content": list(blocks)})
```
逐 item：
| 条件 | 处理 |
|---|---|
| `type=="function_call"` | `inp = json.loads(arguments or "{}")`，失败 `inp={}`；`inp` 非 dict 也 `{}`；push assistant `{"type":"tool_use","id":_anthropic_id(call_id),"name":name,"input":inp}` |
| `type=="function_call_output"` | `output` 是 str → 原样；否则 `_anthropic_parts(output) or ""`；push user `{"type":"tool_result","tool_use_id":_anthropic_id(call_id),"content":o}`（**无 is_error**） |
| `type=="reasoning"` | `continue`（加密推理只对原作者模型有效，丢弃） |
| `role in ("developer","system")` | 直接 `out.append({"role":"system","content": _plain(content)})`（**不合并**、不 push） |
| `role in ("user","assistant")` | `push(role, _anthropic_parts(content))` |
| 其他 | 丢弃 |

### 9.2 `_anthropic_id(raw, mapping)` — L1375-1386
```
已在 mapping → 返回
若 ^[a-zA-Z0-9_-]{1,64}$ 匹配且不在 mapping.values() → 原样用，记入 mapping
否则 stem = re.sub(r"[^a-zA-Z0-9_-]","_", s)[:48].strip("_") or "call"
     cand = f"{stem}_{sha256(s).hexdigest()[:12]}"[:64]
```
注意 `[:48].strip("_")` 的顺序（先截断再去首尾下划线），且 `"call"` 兜底。

### 9.3 `_anthropic_parts(content)` — L1396-1412
| 输入 piece | 输出 |
|---|---|
| content 是 str | `[{"type":"text","text":content}]` 若非空，否则 `[]` |
| `type in ("input_text","output_text","text")` 且 `text` 非空 | `{"type":"text","text":...}` |
| `type=="refusal"` 且 `refusal` 非空 | `{"type":"text","text": p["refusal"]}`（**refusal 当普通文本**） |
| `type in ("input_image","image_url")` | `image_url` 可能是 dict（取 `.url`）或 str；`_data_url` 成功 → `{"type":"image","source":{"type":"base64","media_type":media,"data":data}}`；失败 → `{"type":"text","text":_OTHER_URL_IMAGE}` |
| 其他 | 丢弃（**静默**） |

### 9.4 `to_responses(items)`（Anthropic → Responses）— L1471-1509
| 条件 | 处理 |
|---|---|
| `role=="system"` | `{"type":"message","role":"developer","content":[{"type":"input_text","text":_plain(c)}]}` |
| 其他 role | `blocks = [{"type":"text","text":c}] if c 是 str else [b for b in c or [] if isinstance(b,dict)]` |
| `role=="assistant"` | 遍历 blocks：`type=="text"` 且 text 非空 → 收进 `texts` 为 `{"type":"output_text","text":...}`；`type=="tool_use"` → 若 `texts` 非空先 flush 一条 assistant message，再 append `{"type":"function_call","call_id":b.id,"name":b.name,"arguments": json.dumps(b.get("input") or {})}`；循环后 flush 残留 `texts`。**thinking/redacted_thinking 静默丢弃** |
| `role=="user"` | 遍历 blocks：`type=="tool_result"` → `text = _plain(rc) if rc 是 list else str(rc or "")`；append `{"type":"function_call_output","call_id":b.tool_use_id,"output":text}`；再 `sub = _responses_parts(rc) if rc 是 list else []`；`images = [p for p in sub if p["type"]=="input_image"]` 非空 → 追加一条 `{"type":"message","role":"user","content":images}`（**tool_result 里的图片单独成一条 user 消息跟在 output 后面**）。非 tool_result 的块 → `parts += _responses_parts([b])`；循环后 `parts` 非空 → 一条 user message |

### 9.5 `_responses_parts(blocks)` — L1451-1468
| 输入 | 输出 |
|---|---|
| `type in ("text","input_text","output_text")` 且 text 非空 | `{"type":"input_text","text":...}` |
| `type=="image"` | `src = b.get("source") or {}`；`src.type=="base64"` → `{"type":"input_image","image_url": f"data:{src.get('media_type')};base64,{src.get('data')}"}`；否则 `{"type":"input_text","text":_OTHER_URL_IMAGE}` |
| `type=="image_url"` | url 可 dict 或 str；非空 → `{"type":"input_image","image_url": str(url)}` |
| `type=="input_image"` 且 `image_url` 真 | `{"type":"input_image","image_url": str(b["image_url"])}` |
| 其他 | 丢弃 |

⚠ `f"data:{src.get('media_type')};base64,{src.get('data')}"` —— 缺失时字面量是 `data:None;base64,None`（Python `None` 的 `str` 形式）。Rust 侧需决定是否原样复现 `"None"`；建议复现以便字节级一致。

### 9.6 `responses_to_chat(items)` — L1512-1543
| 条件 | 处理 |
|---|---|
| `type=="reasoning"` | `continue` |
| `type=="function_call"` | `call = {"id":call_id,"type":"function","function":{"name":name or "","arguments":arguments or "{}"}}`；若上一条是 assistant → `setdefault("tool_calls",[]).append(call)`；否则 `{"role":"assistant","content":"","tool_calls":[call]}` |
| `type=="function_call_output"` | `{"role":"tool","tool_call_id":call_id,"content": o if str else _plain(o)}` |
| `role in ("developer","system")` | `chat.note(_plain(content))` → `{"role":"user","content": text}`（**system 变 user 文本**） |
| `role=="user"` | content 是 str → 原样 `{"role":"user","content":c}`；否则 `chat.user(_responses_parts(c or []))` → 全 text 时拼成字符串，否则 text/image_url 块列表 |
| `role=="assistant"` | `text=_plain(content)`；非空时若上一条是 assistant **且无 tool_calls** → 字符串拼接；否则新起 `{"role":"assistant","content":text}` |
| 其他 | 丢弃 |

### 9.7 `chat_to_responses(items)` — L1546-1568
| `role` | 处理 |
|---|---|
| `system`/`developer` | `{"type":"message","role":"developer","content":[{"type":"input_text","text":_plain(c)}]}` |
| `user` | `parts = [{"type":"input_text","text":c}] if c 是 str else _responses_parts(c or [])`；非空才 append `{"type":"message","role":"user","content":parts}` |
| `assistant` | `text=_plain(c)` 非空 → append `{"type":"message","role":"assistant","content":[{"type":"output_text","text":text}]}`；再对每个 `tool_calls` append `{"type":"function_call","call_id": tc.id,"name":fn.name,"arguments": fn.arguments or "{}"}`。**vendor 字段（reasoning_content/reasoning_details）静默丢弃** |
| `tool` | `{"type":"function_call_output","call_id":it.tool_call_id,"output": c if str else _plain(c)}` |

### 9.8 三种格式的 image part 对照

| 语义 | Responses | Anthropic | Chat |
|---|---|---|---|
| 结构 | `{"type":"input_image","image_url":"<url或data URL>"}` | `{"type":"image","source":{"type":"base64","media_type":"image/png","data":"<b64>"}}` | `{"type":"image_url","image_url":{"url":"<url>"}}` |
| 非 data URL（http） | 原样保留 | **丢弃，降级为 text（空串）** | 原样保留 |
| 格式转换时的非 data URL | — | → `{"type":"text","text":_OTHER_URL_IMAGE}` | — |
| tool_result 里的图片 | 拆成独立 user message | 递归清理/保留在 tool_result.content | 不支持（chat 无 tool 内容块，`_plain` 化） |
| 被 API 拒绝后的降级 | `input_text` + `IMAGE_REMOVED` | `text` + `IMAGE_REMOVED`（含 tool_result 内部） | `text` + `IMAGE_REMOVED` |

Chat 的 `user()` 有一个**重要捷径**（L766-767）：所有 part 都是 `input_text` → content 直接是**拼接后的字符串**；否则才用块列表。Responses 的 `user()` 永远保留 parts 列表。

---

## 10. 重试与中断判定

本模块**只提供错误类型与 `retry_after`**，重试策略在 agent 层（`agent.py` 的 `call_model`）。Rust 侧要搬的信号：

| 错误 | 语义 | 上游应做 |
|---|---|---|
| `StreamInterrupted` | 200 了但流/JSON 不完整 | **重试**（不复用半截回复） |
| `StreamFailure` | 流内报错（`response.failed` / `error` / body 带 error） | 按 `retry_after` 决定；code 交给 agent 归类 |
| `HTTPStatusError` | 非 2xx | 由 `status` + `retry_after` 决定 |
| `TimeoutError` | Anthropic 超时 | 重试 |
| `ConnectionError` | Anthropic 连接失败 | 重试 |
| `OSError("cancelled")` | 用户取消（socket tracker） | **不重试** |

**non-retryable 的显式痕迹**（照抄语义）：
- `Chat.send` L882-884：缺 `api_base` 用 `HTTPStatusError(400, ...)` 表达（不是 ValueError）→ 走"400 不重试"。
- `Anthropic.send` L1274-1279：缺 SDK → 400；缺 token → 401（`authentication_error`）。
- `Responses.send` WS 失败时 L321-322：`status in (401,429) or status >= 500` 才转 `HTTPStatusError`（可被 agent 重试判定），其他 4xx 一律降级 HTTP 继续。
- `Chat.send` L896-900：400 且 body 含 `stream_options` → 去掉该字段**重发一次**（这条重试是**模块内**的，不是通用重试）。

超时：只有一个，`response_timeout()`（§6.2），同时用于 HTTP open timeout 和 WS 的 `timeout=`；WS 握手另有 `handshake_timeout=15.0`，实际用 `ht = min(timeout, handshake_timeout)`（ws:L92）。

---

## 11. wsclient.py（RFC 6455 最小实现）

### 11.1 `_proxy_for(scheme, host)` — ws:L33-40
```
host 空/回环(127.0.0.1,localhost,::1)/urllib.request.proxy_bypass(host) → None
proxies = getproxies(); http_scheme = "https" if scheme in ("wss","https") else "http"
proxy = proxies.get(http_scheme) or proxies.get("http")
返回 proxy 当且仅当它以 "http://" 或 "https://" 开头
```

### 11.2 `_connect(host, port, scheme, timeout, on_socket=None)` — ws:L43-82
- 无代理：`socket.create_connection((host,port), timeout)` → `on_socket(raw)` → 返回裸 socket
- 有代理：
  1. 连代理（默认端口 `443` if https 代理 else `8080`），`on_socket(raw)`
  2. https 代理 → `ssl.create_default_context().wrap_socket(raw, server_hostname=phost)`，再 `on_socket`
  3. 发 CONNECT：
     ```
     CONNECT {host}:{port} HTTP/1.1\r\n
     Host: {host}:{port}\r\n
     [Proxy-Authorization: Basic {b64(unquote(user):unquote(pass))}\r\n]
     \r\n
     ```
  4. **一次读 1 字节**直到 buffer 以 `\r\n\r\n` 结尾（注释 ws:L67：避免越过 CONNECT 头边界吞掉隧道数据）；`>65536` → `Closed("proxy CONNECT response too large")`；读到空 → `Closed("the proxy closed during CONNECT")`
  5. 首行 `split()` 的第二段转 int（`.isdigit()` 检查），非 200 → `HandshakeError(code or 502, first, {})`
- 注意这里**不做 TLS 到目标**，TLS 由 `WebSocket.__init__` 在隧道上做。

### 11.3 `WebSocket.__init__(url, headers, timeout=1800.0, handshake_timeout=15.0, on_socket=None)` — ws:L86-134
1. `secure = scheme in ("wss","https")`；`port = u.port or (443 if secure else 80)`；`ht = min(timeout, handshake_timeout)`
2. `raw = _connect(host, port, scheme, ht, on_socket)`
3. `self.sock = wrap_socket(raw, server_hostname=host) if secure else raw`；secure 时再 `on_socket(self.sock)`；`settimeout(ht)`
4. 握手请求（原样，注意顺序与大小写）：
```
GET {path} HTTP/1.1
Host: {u.netloc}
Upgrade: websocket
Connection: Upgrade
Sec-WebSocket-Key: {base64(os.urandom(16))}
Sec-WebSocket-Version: 13
<然后逐条追加传入的 headers，即 Content-Type / Authorization / session_id>
```
   `path = (u.path or "/") + ("?"+u.query if u.query else "")`
5. 读直到 `\r\n\r\n`；到空 → `Closed("the connection closed during the handshake")`
6. 解析 status（非 101 → 读 Content-Length 指定的 body，`close()`，`HandshakeError(status, body_text, headers_lower)`）
7. 校验 `sec-websocket-accept == base64(sha1(key + GUID))`，不符 → `Closed("the server's handshake did not match")`
8. `settimeout(timeout)`（读阶段用完整超时）
9. 任何异常 → `close()` 后重抛

headers 解析：`{k.strip().lower(): v.strip()}`，按第一个 `:` 切分。

### 11.4 帧收发
- `send_json(obj)` → `_send(0x1, json.dumps(obj).encode("utf-8"))`（**默认分隔符**）
- `_send(opcode, data)` ws:L139-151：`mask = os.urandom(4)`；头 `0x80|opcode`，长度 <126 → 1 字节掩码位 `0x80|n`；<65536 → `126 + !H`；否则 `127 + !Q`；payload 用 `_mask`；`_send_lock` 内检查 `closed` 后 `sendall(head+mask+masked)`
- `recv_json()` ws:L162-188：
  - 循环读帧；`n = b2 & 0x7F`，126→`!H`，127→`!Q`；`mask = 读4字节 if b2 & 0x80`；`payload`；掩码解开
  - `op == 0x9` ping → `_send(0xA, payload)` 并 continue
  - `op == 0xA` pong → continue
  - `op == 0x8` close → `Closed(f"closed by the server ({code}) {payload[2:].decode('utf-8','replace')}".strip())`
  - `op in (0x1,0x2)` → 记录 `opcode = op`
  - `message += payload`；`b1 & 0x80`（FIN）→ 返回 `json.loads(message.decode("utf-8"))` if opcode==0x1 else `None`
- `close()` ws:L190-202：置 `closed`；`shutdown(SHUT_RDWR)` 后 `close()`，均吞 `OSError`
- `_mask(data, mask)` ws:L205-209：大整数 XOR（`int.from_bytes` 整段异或）；Rust 用 `mask.iter().cycle()` 逐字节异或即可，结果相同。

---

## 12. calltrace.py（落盘结构）

### 12.1 目录 `trace_dir(root)` — ct:L38-44
```python
root.parent.name == "sessions"  →  root.parent.parent / "trace" / root.name      # $FREEHAND_HOME/trace/<id>
否则                            →  root.parent / f".{root.name}.trace"           # <root 的同级隐藏目录>
```
即 trace **永远在 session 目录之外**（模型不能读到被删掉的上下文）。

两个文件：`blobs.jsonl`、`requests.jsonl`（ct:L72）。

### 12.2 记录格式

`blobs.jsonl`（每个不同的 JSON 值存一次）：
```json
{"h":"<sha256 of compact json>","v":<该值>}
```
`h` 是 **紧凑** JSON（`separators=(",",":")`、`ensure_ascii=False`、保序）的 sha256 hex（ct:L47-52）。

`requests.jsonl` 每行一条：

```jsonc
// 1) 一次请求
{"n":7,"kind":"request","ts":1700000000.123,"turn":5,"frame":"<h of body with key→HOLE>",
 "key":"input","keep":41,"add":["<h>", ...],"items":43,"sha":"<sha256 of 默认分隔符 json>","bytes":12345,
 "cache_points":[3]}          // cache_points 仅在 Claude 且有断点时出现

// 2) 结果（同 n，可能多条=重试）
{"n":7,"kind":"response","ts":...,"ok":true,"latency_s":12.3,"output":["<h>",...],"usage":{...}}
{"n":8,"kind":"response","ts":...,"ok":false,"status":429,"error":"<整个错误 body>"}

// 3) 上下文编辑
{"kind":"edit","ts":...,"turn":9,"when":"mid-turn","removed":["<h>",...],"added":["<h>",...],"after":["<h>",...]}

// 4) 附加说明
{"n":7,"kind":"summary","ts":...,"text":"**Checking the tests** ..."}
```

字段语义：
- `frame` = 整个 body 但把 `key` 指向的列表替换成字符串 `"<items>"`（HOLE，ct:L35）
- `keep` = 与上一次请求的 item 哈希序列**前缀相同**的长度
- `add` = 本次 item 哈希中 `keep` 之后的部分
- `items` = 本次 item 总数
- `sha` = `sha256(json.dumps(sent))`，`sent` 是**打了 cache 断点后的**完整 body，**默认分隔符**（ct:L100-105），`bytes` = 该字节串长度
- `output` 存哈希列表（不存原文）

### 12.3 `Trace` 类 — ct:L68-129
- `__init__(directory)`：`mkdir(parents=True)`；扫 `blobs.jsonl` 中 **以 `{"h":"` 开头**的行取 `line[6:70]` 作为已见哈希；扫 `requests.jsonl` 重放到 `self.n`、`self.last`（`last[:keep] + add`）
- `put(value) -> h`：紧凑 JSON → sha256；未见则追加一行并记入 `seen`
- `request(body, key, turn, cache_points=None) -> n`：
  ```
  hs = [put(it) for it in body[key] or []]
  keep = 最长公共前缀(len)
  sent = {**body, key: mark_cache_points(items, cache_points)} if cache_points else body
  raw = json.dumps(sent).encode()          # 默认分隔符
  n += 1
  写 {n, kind:"request", ts: round(time,3), turn, frame: put({k: HOLE if k==key else v}),
     key, keep, add: hs[keep:], items: len(hs), sha: sha256(raw), bytes: len(raw), [cache_points]}
  last = hs
  ```
- `response(n, ok, **fields)`：若 `output` 是 list → 换成哈希列表；写 `{n,kind:"response",ts,ok,**fields}`
- `note(n, kind, **fields)`：写 `{n,kind,ts,**fields}`（`kind` 如 `"summary"`）
- `edit(turn, when, old, new)`：`before/after` 各自 put；写 `removed`（在 before 不在 after）、`added`（在 after 不在 before）、`after`
- `_write(rec)`：`_json(rec) + "\n"` 追加，`_json` = `ensure_ascii=False, separators=(",",":")`

`mark_cache_points(items, points)`（ct:L55-65）：返回**新 list**（不原地改）；对每个 `i`：`content[-1] = {**content[-1], "cache_control":{"type":"ephemeral"}}`。`points` 为空 → 返回**原 list 引用**。

### 12.4 `Reader` 类 — ct:L146-182
- 加载 `blobs: {h: v}`；`requests: {n: rec}`（重放 `list`）；`responses: {n: [rec,...]}`；`edits`/`notes` 列表
- `body(n)`：`frame = dict(blobs[rec.frame])`；`frame[rec.key] = mark_cache_points([blobs[h] for h in rec.list], rec.cache_points)`
- `check(n)`：`sha256(json.dumps(body(n)))` == `rec["sha"]`（**默认分隔符**，与写入一致）
- `output(n)`：第一条 `ok` 且有 `output` 的 response 的哈希列表还原
- `_lines(path)`：逐行 `json.loads`，坏行（崩溃截断）静默跳过

Rust 侧坑：`check` 依赖 Python `json.dumps` 的**默认分隔符（`, ` `: `）+ 键插入顺序 + `ensure_ascii=True`**（`_sha` 走 `json.dumps` 无参），而 blob 的 `_json` 是**紧凑 + ensure_ascii=False**。两套序列化并存，不能统一成一个。

---

## 13. 边界条件与坑（Rust 侧最易走样）

1. **两套 JSON 序列化**：blob 紧凑+非 ASCII 原文；request `sha` 默认分隔符+`\uXXXX` 转义。混淆会导致 `Trace.Reader.check` 永远 false。
2. **空流**：Responses 立即 `StreamInterrupted("the stream ended before response.completed")`；Chat 只在 `not done and finish is None` 时报 `"the stream ended before its final chunk"`，即 **Chat 有 finish_reason 没 [DONE] 是合法的**。
3. **截断 JSON**：SSE 单行 `json.loads` 失败 → `continue`（跳过），不中断；而 `_lines` 里坏行也跳过。Rust 用 `serde_json::from_str` 时同样要 `continue` 而非 `?`。
4. **缺失 usage**：Chat `usage()` 全 0 结构；Anthropic 也全 0。要区分"没给"与"真的 0"，得另存 `Option<Usage>`。
5. **缓存字段命名差异**：
   - Chat：`prompt_tokens_details.cached_tokens`，回退 `prompt_cache_hit_tokens`；写入 `cache_write_tokens`
   - Anthropic：`cache_read_input_tokens` / `cache_creation_input_tokens`，且 `input_tokens` **不含**缓存，要相加
   - Responses：`input_tokens` **已含** cached（注释 L16-18）
6. **`_text` 不认 `input_text`**（L179），`_plain` 认（L1393）。别合并这两个。
7. **`or` 的 falsy 语义**：大量 `x or default`、`a or b`。Rust 的 `Option` 必须照搬"0/空串/false 都等于缺失"。例：`int(details.get("cached_tokens") or u.get("prompt_cache_hit_tokens") or 0)`。
8. **`"id": None` 显式写 null**：`Responses.digest` 的 message 分支（L235）会写入 `id: null`；`clean_block` 只清 Anthropic 的块。
9. **非 ASCII**：`json.dumps(body)` 默认 `ensure_ascii=True` 发到 HTTP；中文会变成 `\uXXXX`。语义等价，但**字节不同**，若 Rust 侧要与旧 trace 校验必须复现。
10. **图片 data URL**：只有 `data:...;base64,...` 被接受；`;charset=` 会被算进 `media_type`（`_data_url` 只按 `;base64,` 切）。Anthropic 的 `user()` 对**非 data URL 图片静默降级成 text（丢内容）**，而 `_anthropic_parts` 会留 `_OTHER_URL_IMAGE` 提示 —— 两处行为不同。
11. **uuid 规范化**：`str(uuid.UUID(x))` 同时用于 Responses 的 `session_id` 头和 Chat 的 `x-session-id` 头；传非法字符串会**抛异常**。Rust 用 `uuid::Uuid::parse_str` 后 `to_string()`。
12. **header 名不同**：Responses `session_id`（下划线）；Chat `x-session-id`（连字符）。
13. **tool call 增量拼装**：Chat 按 `index` 分槽，`id` 后者覆盖前者，name/arguments **字符串追加**；vendor 字段（dict）是**浅合并**；缺 id 时补 `call_{n}`（n 从 0 起）。Responses 完全不拼（只收完整 item）。
14. **`output_index` 排序**：Responses 侧 `sorted(items, key=output_index)`，稳定排序；缺失用 `len(items)` 兜底。
15. **`Chat.read_stream` 的 usage 是整块替换**（`usage = chunk["usage"]`），不是合并；有的服务最后一块 usage 为 `{}`（空 dict 是 falsy）→ 不会覆盖。
16. **`thinking` 关不掉的模型**：glm-5.3、minimax-m3.1、minimax-m2.x、mistral-large-4 的 off 分支返回 `{}` 或 `enabled`，照抄别"修正"。
17. **`max_output_tokens` 参数名三分**：Responses `max_output_tokens`；Chat `max_tokens`（或 o1/o3/o4/gpt-5/gpt-6 系用 `max_completion_tokens`）；Anthropic `max_tokens`（默认 128000，老模型 64000）。
18. **Anthropic 的 system 降级**：不合规的 system 消息在 `params` 里变成 `role:"user"`（原地 `dict(m, role="user")`），但 transcript 不改 —— Rust 侧要写"投影"，不要写回。
19. **`pair_calls` 都是原地改 list**（`items[:] = out` / `items.insert`），返回新增数；Rust 用 `&mut Vec<T>`。
20. **WS 的 `_steered`**：已插进 transcript 的插话文本列表，agent 用它清 inbox；漏掉会导致重复插话。
21. **`response_timeout` 的下限 0.001** 与 WS `ht = min(timeout, 15.0)`：握手超时可能比读超时小得多。
22. **`_retry_after` 需要 HTTP-date 解析**（`parsedate_to_datetime`），不只是秒数。
23. **`StreamFailure` 的 `retry_after` 有两条来源**：构造时从 body 的 `error.retry_after_ms`，`_post` 里再从响应头补（仅当仍为 None）。
24. **`Chat.send` 的 `stream_options` 重试**只看**错误 body 子串**，且只重试一次，且 `_no_stream_options` 是**粘性**的（后续所有请求都不带）。
25. **Anthropic `relay`** 对所有未识别事件都调 `_check_cancel()` —— 这是唯一的取消检查点，漏掉会让取消无效。
26. **`convert` 同格式返回原 list 引用**（不是拷贝）；Rust 侧注意 `Vec` 的 move 语义，别意外复制大幅拖慢。

---

## 14. 模块导出清单（Rust 顶层 API 建议）

```rust
// providers.rs
pub const RESPONSES: &str = "openai-responses";
pub const ANTHROPIC: &str = "anthropic";
pub const CHAT: &str = "openai-chat";

pub enum Provider { Responses(Responses), Anthropic(Anthropic), Chat(Chat) }
impl Provider {
    pub fn get(name: Option<&str>) -> Result<Provider, ValueError>;  // 默认 RESPONSES；未知 → Err("unknown provider {name!r}; choose one of {列表}")
    pub fn user(&self, parts: &[Value]) -> Value;
    pub fn note(&self, text: &str) -> Value;
    pub fn add_note(&self, agent: &mut Agent, text: &str);
    pub fn tool_result(&self, call_id: &str, output: &str) -> Value;
    pub fn digest(&self, resp: &Value, keep_reasoning: bool) -> (Vec<Value>, Vec<Call>, String);
    pub fn open_calls(&self, items: &[Value]) -> Vec<String>;
    pub fn pair_calls(&self, items: &mut Vec<Value>, text: &str) -> usize;
    pub fn strip_images(&self, items: &mut Vec<Value>) -> usize;
    pub fn strip_reasoning(&self, items: &mut Vec<Value>) -> usize;
    pub fn send(&self, agent: &mut Agent, token: Option<&str>, kind: &str) -> Result<Value, ProviderError>;
}

pub fn iter_sse(lines: impl Iterator<Item = Bytes>) -> impl Iterator<Item = (Option<String>, String)>;
pub fn read_stream(lines: ..., listener: Option<&dyn Fn(&str, &Value)>) -> Result<Value, ProviderError>;
pub fn check_json_reply(data: &Value, complete: impl Fn(&Value) -> bool) -> Result<Value, ProviderError>;
pub fn response_timeout(agent: &Agent) -> f64;
pub fn retry_after(headers: &HeaderMap) -> Option<f64>;
pub fn deployment(model: &str, accounts: Option<&IndexMap<String, String>>) -> String;
pub fn claude_name(model: &str) -> &str;
pub fn takes_system(model: &str) -> bool;
pub fn api_key(env_name: Option<&str>) -> Option<String>;
pub fn convert(items: Vec<Value>, src: &str, dst: &str) -> Option<Vec<Value>>;
pub fn to_anthropic(items: &[Value]) -> Vec<Value>;
pub fn to_responses(items: &[Value]) -> Vec<Value>;
pub fn responses_to_chat(items: &[Value]) -> Vec<Value>;
pub fn chat_to_responses(items: &[Value]) -> Vec<Value>;

// wsclient.rs
pub struct WebSocket { ... }
impl WebSocket {
    pub fn connect(url: &str, headers: &[(String,String)], timeout: f64, handshake_timeout: f64,
                   on_socket: Option<&dyn Fn(&TcpStream)>) -> Result<WebSocket, WsError>;
    pub fn send_json(&mut self, v: &Value) -> Result<(), WsError>;
    pub fn recv_json(&mut self) -> Result<Value, WsError>;
    pub fn close(&mut self);
}
pub enum WsError { Handshake { status: u16, body: String, headers: HashMap<String,String> }, Closed(String), Io(std::io::Error) }

// calltrace.rs
pub fn trace_dir(root: &Path) -> PathBuf;
pub fn mark_cache_points(items: Vec<Value>, points: Option<&[usize]>) -> Vec<Value>;
pub struct Trace { ... }   // put / request / response / note / edit
pub struct Reader { ... }  // body / check / output
```

---

## 15. 待确认项（Rust 实现前需要拍板的取舍）

1. `_post` 的 `json.dumps(body)` 用**默认分隔符 + ensure_ascii=True**。若要求与旧 trace 字节级可比 → 必须复现；若只要语义等价 → 可用紧凑 UTF-8，但要放弃 `Trace.check` 对旧数据的校验。
2. `read_stream` / `check_json_reply` 里 `type(data).__name__`、`None`→`"None"`（§9.5）这些 Python 特有字符串，是否要逐字复现（影响模型可见的错误文案）。
3. Anthropic 走 SDK 的 beta 端点（`/v1/messages?beta=true`）。Rust 侧用 reqwest 手写时，**必须**带上 SDK 自动加的 `anthropic-version` 与 beta 头，否则 adaptive thinking / `cache_control` 顶层 / `output_config` 会被服务端拒绝。
4. `agent._on_stream` 的连接式回调在 Rust 里是 `&mut Agent` 借用下的闭包 —— 需要 `Rc<RefCell<>>` 或把 stream 回调改成"返回事件列表 + 主循环消费"，后者更干净但会改变流式显示的实时性。
