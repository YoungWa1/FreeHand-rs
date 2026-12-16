# providers / wsclient / calltrace —— Rust 实现手册

> **本文只补两层**：*怎么原样实现*（模块切分、类型、构造顺序、状态机）与 *怎么验证*（假服务器、逐场景断言、请求对账）。
> 接口、字段、常量、算法逐步已在 `docs/02-runtime-providers.md`（下称**规格**）里给全，本文不重复；凡规格已写透的细节，本文只给"落地时具体怎么写"和"错了会怎样"。
>
> 行号约定同规格：`L###` = `providers.py` 行；`ws:L###` = `wsclient.py` 行；`ct:L###` = `calltrace.py` 行。

> **0.1.4 更正（2026-12-10）**：`Provider` 有 **4** 个变体（多 `Copilot`），`PROVIDERS` 四项；Python 的默认 UA 是
> `freehand/<VERSION>`（不是 `Python-urllib`）；`Chat.send` 对 `opencode.ai` 加 `x-opencode-session`；
> `Anthropic.params` 多 `joined_results` 与 `materialize_images`，且 `effort none/off` 映射为 `thinking disabled`。
> 下文与正文冲突处，以本节为准。

---

## 1. 实现蓝图

### 1.1 文件切分

`freehand-rs` 已有 8 个 crate；下面是建议的模块切分（实际落点以 `crates/freehand-providers/src` 为准）：

```
src/runtime/
  providers/
    mod.rs          常量 L47/L1366、Provider enum、get() L1579、PROVIDERS/FORMAT_NAMES
    error.rs        StreamFailure L50-64、StreamInterrupted L67-68、HTTPStatusError L139-144
    sse.rs          行切分器 + iter_sse L71-91
    jsonpy.rs       Python 兼容序列化（三套模式，见 1.3）
    http.rs         _post L591-612、_retry_after L147-160、response_timeout L163-165、abort
    responses.rs    Responses L206-479、read_stream L97-124、check_json_reply L127-139 的两个谓词
    responses_ws.rs send_ws L352-459、steerable L337-350
    chat.rs         Chat L756-1012 + 族辅助 L616-753
    anthropic.rs    Anthropic L1068-1363 + deployment/claude_name/takes_system L1026-1065
    convert.rs      L1369-1577
  wsclient.rs       L1-209
  calltrace.rs      L1-182
```

切分依据（不是按 Python 类机械对应）：

| 模块 | 为什么单列 | 关键判据 |
|---|---|---|
| `sse.rs` | `iter_sse` 被 Responses 与 Chat 共用手动调用（L99、L949），且必须自己做跨 chunk 行切分（规格 §3 末条） | 纯函数，无 agent 依赖 |
| `error.rs` | 三类错误的**类型区分**驱动重试（规格 §10）；`StreamFailure` 的 `retry_after` 有两条来源（L58-64 构造、L604-607 `_post` 补） | 不能合并成一个 `ProviderError::Stream` |
| `responses.rs` | `read_stream` 是**顶层函数**（L94），`Chat.read_stream` 是**方法**（L941），两者同名不同职责，切分时别混 | 前者只给 Responses |
| `http.rs` | `_post` 同时被 Responses（L330）与 Chat（L894/L900）调用；Content-Type 分流（L600-601）是唯一共用判定点 | 一个函数两种 body 产出 |
| `convert.rs` | 折线路由 src→Responses→dst（L1571-1577），与 provider 的 send 路径完全无关，只复用 `Chat::user`（L1535） | 无网络、无 agent |

### 1.2 枚举还是 trait

**结论：`enum Provider` 是唯一实现，`trait` 只用于 `AgentHost`（1.8）与可替换传输层；不要为每个 provider 定义 trait object。**

理由（逐条对应源码）：

1. provider 全部**无实例状态**：三个类的所有方法只读 `self.name/api_base/api_key_env/image_part`（L189-192、L760-763、L1072-1075），字段从不写。`enum` 的变体可以是零大小结构体。
2. 分发点需要一个**字符串 → 实例**的注册表：`PROVIDERS`（L1366）+ `get(name)`（L1579-1583）。`enum` 天然可 `match`，且 `FORMAT_NAMES`（L1370）与 `convert` 的 `src/dst` 判定（L1573-1576）都需要名字。
3. Python 的"类本身即可调用"（`PROVIDERS[RESPONSES]()`）对应 Rust 的 `Provider::Responses(Responses)` 构造；`get` 的错误文案必须逐字：`unknown provider {name!r}; choose one of {', '.join(PROVIDERS)}`（L1583）——`{name!r}` 是 Python repr，Rust 需 `format!("{name:?}")` 并注意 `None` → `None`、字符串 → `'x'`（单引号）。

骨架：

```rust
pub const RESPONSES: &str = "openai-responses";
pub const ANTHROPIC: &str = "anthropic";
pub const CHAT: &str = "openai-chat";

pub struct Responses;
pub struct Anthropic;
pub struct Chat;
pub struct Copilot;

pub enum Provider {
    Responses(Responses),
    Anthropic(Anthropic),
    Chat(Chat),
    Copilot(Copilot),
}

impl Provider {
    pub fn get(name: Option<&str>) -> Result<Provider, ProviderError>; // L1579-1583，错误文案逐字
    pub fn name(&self) -> &'static str;                                // L47
    pub fn image_part(&self) -> &'static str;                          // L192 / L763 / L1075
    pub fn user(&self, parts: &[Value]) -> Value;                      // 三个实现差异极大，见 1.7
    pub fn note(&self, text: &str) -> Value;                           // L197 / L776 / L1087
    pub fn tool_result(&self, call_id: &str, output: &str) -> Value;   // L221 / L782 / L1153
    pub fn digest(&self, resp: &Value, keep: bool) -> (Vec<Value>, Vec<Call>, String);
    pub fn open_calls(&self, items: &[Value]) -> Vec<String>;
    pub fn pair_calls(&self, items: &mut Vec<Value>, text: &str) -> usize;
    pub fn strip_images(&self, items: &mut Vec<Value>) -> usize;
    pub fn strip_reasoning(&self, items: &mut Vec<Value>) -> usize;
    pub fn send(&self, host: &mut dyn AgentHost, token: Option<&str>, kind: Kind) -> Result<Value, ProviderError>;
}
```

**不要把 provider 做成 trait 的原因**还有一个测试层理由：Python 的测试从来不替换 provider，而是替换**服务器**（`tests/fakes.py` L69-111、`tests/fake_providers.py` L21-46）。Rust 照做即可，trait 化 provider 只会多一层间接。

### 1.3 三套 JSON 序列化（第一个必错点）

源码里同时存在**三种**字节形态，用途不同、绝不能合并：

| # | 用途 | Python 调用 | 分隔符 | 非 ASCII | 行号 |
|---|---|---|---|---|---|
| A | **HTTP 请求体**；`StreamFailure` 的 body；`check_json_reply` 截断串；Anthropic `arguments` 字符串；`trace.sha` | `json.dumps(x)` | `", "` / `": "` | `\uXXXX` 转义 | L593、L118、L133、L135、L1168、L1491、ct:L101 |
| B | **blob 文本**、`requests.jsonl` 每一行、`frame` | `json.dumps(x, ensure_ascii=False, separators=(",", ":"))` | `","` / `":"` | UTF-8 原文 | ct:L47-48、ct:L129 |
| C | **SSE 事件透传** | 不重新序列化，原始 `data` 串直接进 `StreamFailure.body`（L120）与 listener（L108） | 原样 | 原样 | L119-120 |

**Rust 侧可用 `serde_json` 的 features 一次解决一半**：

```toml
serde_json = { version = "1", features = ["preserve_order", "arbitrary_precision", "float_roundtrip"] }
```

* `preserve_order`：`Value::Object` 用 `IndexMap`，键序可保（规格 §0 已定此调）。
* `arbitrary_precision`：**关键**。开启后数字以原始字面量保存在 `Number` 内，`to_string()` 基本原样吐回。于是从 transcript / 请求体 / blob 读进来的数字**不会被 ryu 重排**（**更正 2026-12-15**：实测 `serde_json 1.0.154` 下**指数拼写会被规范化**——`1e3→1e+3`、`1e308→1e+308`、`1e309→1e+309`、`E→e`、指数缺符号补 `+`；尾数与显式正负号保留。上游 `json.dumps` 总带 `e±NN`，故对上游生成的数据无影响；矩阵见 `crates/freehand-core/tests/number_fidelity.rs` 与 `docs/18` L-57），A/B 两套的"数字部分"自动一致。不开的话 `1e+20` 会被写成 `1e20`、`1e-07` 写成 `1e-7`、超出 `u64/i64` 的整数会被降级成 `f64`（精度丢失）。
* `float_roundtrip`：不开 `arbitrary_precision` 时保证 f64 往返最短表示。

但 **`arbitrary_precision` 不解决字符串转义**：A 模式要求 `ensure_ascii=True`（中文 `中` → `\u4e2d`，小写 hex，BMP 外字符用 UTF-16 代理对 `\ud83d\ude00`）。必须自己实现 `serde_json::ser::Formatter`：

```rust
struct PyAsciiFormatter;   // 实现 write_string_fragment / write_char_escape
struct PyCompactFormatter; // 紧凑 + 不转义非 ASCII（B 模式）
```

**逐字段决定用哪种**（这是"哪些必须 Value 保序透传"的答案）：

| 数据 | 表示 | 为什么 |
|---|---|---|
| 请求 `body`（全部四个 provider 的 params/body） | `Value` + `IndexMap`，A 模式序列化 | 字段插入顺序有语义（L289-301、L870-878、L1256-1268），且 `sha` 是 `json.dumps(sent)`（ct:L101） |
| transcript `items` | `Value` 数组，原样 | L286 的剥 `id` 是"重建新对象"（须保持其余键序），L231/L239 的 `{k: it[k] for k in (...) if k in it}` 是**按固定键序重建** |
| 工具 spec | `Value` | `parameters` 是任意 JSON Schema（L836-837、L1240-1241） |
| SSE 事件 `d` | `Value` | listener 直接收到（L108），agent 将其用于显示与 trace 的 `output` 哈希 |
| `usage` | 读入用强类型 helper，**输出用 `Value` 按固定键序手工构造** | 键序固定（L930-939、L1335-1338），但值来自不同命名（见 §1.6） |
| Chat 的 tool-call 槽 | 强类型 `ToolCallSlot`（1.5），末尾转 `Value` | 只有三个固定键 + vendor 透传 |
| `frame` / `blobs` / `requests.jsonl` 记录 | `Value` | B 模式，键序必须与"首次写入时"一致才能 `check`（ct:L175-176） |
| 配置 `cfg` | **可以强类型**（`Config` struct），但所有 `cfg.get(x)` 的 falsy 语义要模拟 | 见 1.6 最后一条 |

### 1.4 SSE 解析状态机

两层，别混成一层：**字节→行**（自己写，跨 chunk）与**行→事件**（照抄 L71-91）。

```rust
struct LineSplitter { buf: Vec<u8> }   // 只按 b'\n' 切；行尾的 \r / \n 留给 iter_sse 剥

impl LineSplitter {
    fn push(&mut self, chunk: &[u8]) -> Vec<Vec<u8>> {
        self.buf.extend_from_slice(chunk);
        let mut out = vec![];
        while let Some(i) = self.buf.iter().position(|&b| b == b'\n') {
            out.push(self.buf.drain(..=i).collect());   // 含结尾 \n，与 Python 文件迭代一致
        }
        out
    }
    fn finish(&mut self) -> Option<Vec<u8>> {            // EOF：残留半行也要交出去
        if self.buf.is_empty() { None } else { Some(std::mem::take(&mut self.buf)) }
    }
}

// 事件状态机（逐行对应 L76-91）
struct SseIter { event: Option<String>, data: Vec<String> }

fn on_line(l: &[u8]) -> Option<(Option<String>, String)> {
    let s = String::from_utf8_lossy(l);                 // L76 decode("utf-8","replace")
    let s = s.trim_end_matches(['\r', '\n']);           // L76 rstrip("\r\n")：剥全部，不是剥一个
    if s.is_empty() {                                    // L77-81
        let ev = if data.is_empty() { None } else { Some((event.take(), data.join("\n"))) };
        event = None; data.clear();
        return ev;
    }
    if s.starts_with(':') { return None; }               // L82-83 注释行
    let (field, value) = match s.split_once(':') {       // L84 partition(":")
        Some((f, v)) => (f, v),
        None => (s, ""),
    };
    let value = value.strip_prefix(' ').unwrap_or(value); // L85 只去一个空格
    match field {
        "event" => event = Some(value.to_string()),      // L86-87
        "data"  => data.push(value.to_string()),         // L88-89
        _ => {}                                          // L89 其他字段忽略（大小写敏感！）
    }
    None
}
// 收尾：L90-91 循环外若 data 非空再 flush 一次
```

**必须照抄的四个细节（每个都有人踩）**：

1. **只按 `\n` 切行**。`\r` 单独出现**不是**行边界（Python 文件迭代也不切）。切完再 `trim_end_matches(['\r','\n'])`。若按 `\r\n`/`\r`/`\n` 全切，`data` 里含 `\r` 的值会被误切。
2. **`event` 大小写敏感**：`Event:` 被忽略（L86），因为 `partition` 后 `field` 是 `"Event"`。
3. `data` 多行用 `"\n".join`（L79、L91），不是 `""`。
4. **EOF 要 flush 残留行再 flush 残留 data**，否则"没有结尾空行的流"会丢最后一条（规格 §3 第 6 条）。

`[DONE]` 不在 sse 层处理：Responses 用 `data.strip() == "[DONE]"` 判（L100），Chat 同（L950）。注意 `strip()` 是行首尾**全部空白**，不是 `trim_start`。

### 1.5 tool call 增量拼装（Chat）

Python 用 `dict[int, dict]` 分槽（L944、L980-992）。Rust 建议：

```rust
#[derive(Default)]
struct ToolCallSlot {
    id: Option<String>,
    type_: Option<String>,           // 默认 "function"，但会被 delta 里的 type 覆盖
    function_name: String,
    function_arguments: String,
    extra: IndexMap<String, Value>,  // vendor 字段，浅合并（L989-992）
}

struct ToolCallAcc { slots: BTreeMap<i64, ToolCallSlot> }  // 按 index 升序，收尾即 sorted
```

逐条约束（对应行）：

| 行为 | 源码 | 注意 |
|---|---|---|
| 取槽 | `calls.setdefault(int(tc.get("index", len(calls))), {...})` L980-981 | `int()` 是 Python 的强转：`"3"`→3、`3.7`→3、`True`→1、`None`→**抛 TypeError**。Rust 需 `coerce_py_int(&Value) -> Option<i64>`，`None` 时**报错**而不是 0 |
| id | `slot["id"] = tc.get("id") or slot["id"]` L982 | **后到的覆盖先到的**；空串/None 不覆盖（`or`） |
| name | `+= fn.get("name") or ""` L984 | **字符串追加**，不是覆盖（分片到达） |
| arguments | `+= fn.get("arguments") or ""` L985 | 同上 |
| vendor 字段 | L987-992 | 排除 `index/id/type/function`；`v is not None` 才写；若两边都是 dict 则**浅合并**（`{**slot[k], **v}`），否则直接替换 |
| 收尾 | `[calls[i] for i in sorted(calls)]` L1002 | 按 **index 数字升序**，不是首次出现序 |
| 补 id | `c["id"] = c["id"] or f"call_{n}"` L1004 | `n` 是排序后 enumerate，**0 起** |

注意 Responses **完全不拼装**：只收 `response.output_item.done` 的完整 item（L109-110）。所以"增量拼装"只是 Chat 的问题，别做成通用层。

### 1.6 流式与非流式两条路径怎么共用

三条路径的共用点各不相同，必须分开写：

**Responses**：共用发生在 `_post` 的**内部分流**（L600-601）与 `send` 末尾的 `check_json_reply`（L333-334）。

```
post(url, headers, body) ->
  if status != 2xx: HTTPStatusError(status, body_text, retry_after(headers))    // L611-612
  ctype = headers.get("content-type") or ""
  if "event-stream" in ctype || (body.stream == true && !ctype.contains("json")):
      Sse(read_stream(lines, listener))          // L601-603；StreamFailure 时补 retry_after (L604-607)
  else:
      Json(serde_json::from_str(body_text)?)     // L608：解析错误**直接冒出去**，不包装
```

`check_json_reply`（L124-136）是两条路径的**唯一共同出口**，谓词为
`d.status ∈ {"completed","incomplete"} && d.output.get([]) 是数组`（L333-334）。注意 `d.get("output", [])` 的默认值：**`output` 缺失也算通过**，写成"必须有 output"就会把合法的 `{"status":"completed"}` 判失败。

**Chat**：共用发生在 `read_stream` 与 `from_json` **产出同一种归一化结构**（都含 `output`/`usage`/`model`/`status`/`refusal`/`incomplete_details`）。判"这次是流式装配的"靠键存在性：

```python
if isinstance(out, dict) and "output" in out and "usage" in out:   # L903
    return out
return self.from_json(check_json_reply(out, lambda d: bool(d.get("choices")) and
        isinstance((d["choices"][0] or {}).get("message"), dict) and
        (d["choices"][0] or {}).get("finish_reason") is not None))  # L906-907
```

Rust 侧**不要**用"值里有没有 output 键"这种脆弱判定：让 `_post` 返回 `enum Raw { Sse(Value), Json(Value) }`，由 `Raw` 变体直接决定走哪条，语义等价且可测。但**保留 L903 那个判断作为兜底**（有兼容网关会回一个恰好含 `output` 的 JSON）。

**Anthropic**：没有真正的非流式分支。`client.beta.messages.stream(...)` 永远走流（L1289），`relay` 逐事件转发（L1294-1295），最后由 `get_final_message()`（L1296）聚合成一个 message 字典，**之后的所有逻辑（`stop_reason` 检查、usage 映射、digest）与"非流式 message"完全一致**。Rust 侧用 reqwest 手写 SSE 时，需要自己的 accumulator：按 `content_block_start/index` 建块、`content_block_delta` 追加（`text_delta.text` / `thinking_delta.thinking` / `input_json_delta.partial_json`）、`content_block_stop` 收尾、`message_delta` 取 `stop_reason`/`usage`、`message_stop` 结束——**这一层 SDK 替 Python 做了，Rust 必须自己实现**（规格 §8.C 只写了 relay，没写 accumulator，这是规格的缺口）。

三类"结束判定"必须分开（见 §4.3）：

| provider | 合法结束 | 缺了报什么 |
|---|---|---|
| Responses | `response.completed` 或 `response.incomplete`（L111-115） | `StreamInterrupted("the stream ended before response.completed")` L121 |
| Chat | `[DONE]` **或**任一 `finish_reason`（L994） | `StreamInterrupted("the stream ended before its final chunk")` L995 |
| Anthropic | 有 `stop_reason`（L1318-1323） | `StreamInterrupted("the stream ended before message_stop (no stop_reason)")` L1323 |

### 1.7 `body`/`params` 的构造顺序（照抄即正确）

字段插入顺序直接决定请求字节与 `sha`，所以要按**行序**写构造语句，不要用结构体字面量再排序。

**Responses.body（L284-302）**：`model, instructions, input, tools, parallel_tool_calls, reasoning, store, include, stream` → 条件 `reasoning.summary`（L296-297）→ `prompt_cache_key`（L298-299）→ `max_output_tokens`（L300-301，且 `not plan`）。两条易错：

* `prompt_cache_key` 用**原始** `agent.meta["session_id"]`（L299），而 header 用 `str(uuid.UUID(...))` **规范化**形式（L313）。二者不同。
* `input` 的构造（L286）先 `sendable` 过滤（L277-282）再剥 `id`，且剥 `id` 只对 `type ∈ {message, reasoning, function_call}`（L275）。剥的方式是**重建对象**（`{k:v for k,v in it.items() if k != "id"}`），在 `IndexMap` 里就是 `shift_remove("id")`——用 `swap_remove` 会打乱其余键序。

**Chat.body（L839-879）**：`model, messages, tools, stream`（L870-871）→ `stream_options`（L872-873，且 `!_no_stream_options`）→ `max_tokens`/`max_completion_tokens`（L874-876）→ `_chat_effort` 展开（L877）→ `request_extra` 覆盖（L878）。`_chat_effort` 返回的是**要 update 进 body 的片段**（不是 body 的子键），所以它的分支顺序（L654-705）与命中即返回必须一致；glm-5.3 的 off 分支**也返回 enabled**（L672-674，故意的）。

**Anthropic.params（L1243-1269）**：`model, max_tokens, system, messages, tools, cache_control`（L1256-1259）→ `thinking`、`output_config`（L1264-1266，仅 `not old`）→ `tool_choice`（L1267-1268）。`system` 降级（L1253-1255）是**投影**：`dict(m, role="user")` 产生新字典，`agent.items` 不变——Rust 里必须是 `clone + 改 role`，不能 `items_mut()[i]["role"] = "user"`。

### 1.8 与 agent 的接口（Python duck typing → trait）

规格 §0.1 已列属性。Rust 用 object-safe trait，**避免 `Rc<RefCell<>>`**：

```rust
pub trait AgentHost {
    fn cfg(&self) -> &Config;                       // cfg.get(...) 的 falsy 语义见 §4.5
    fn items(&self) -> &[Value];
    fn items_mut(&mut self) -> &mut Vec<Value>;
    fn prompt(&self) -> &str;
    fn tools(&self) -> &[Value];
    fn session_id(&self) -> &str;                   // 用于 prompt_cache_key 与 uuid 头
    fn sending(&mut self, body: &Value, key: &str, cache_points: Option<&[usize]>); // L315/L892/L1284
    fn on_stream(&mut self, kind: &str, data: &Value);                              // L108/L330...
    fn check_cancel(&self) -> Result<(), ProviderError>;                            // L325/L1303...
    fn account(&mut self, resp: &Value);                                            // L435
    fn fallback_http(&mut self, detail: &str);                                      // L323/L327
    fn set_abort(&mut self, f: Option<AbortHandle>);                                // L510-518
    fn set_steer(&mut self, f: Option<SteerSender>);                                // L394/L453
    fn steerable(&self) -> bool;                                                    // L344
    fn ws_off(&self) -> bool;                                                       // L344
    fn no_stream_options(&self) -> bool;                                            // L872
    fn set_no_stream_options(&mut self, v: bool);                                   // L897
    fn set_last_transport(&mut self, t: Transport);                                 // L328/L361
    fn set_response_started(&mut self, v: bool);                                    // L329/L364/L597
    fn request_ends(&self) -> &[usize];                                             // L1283
    fn set_request_ends(&mut self, v: Vec<usize>);                                  // L1324
}
```

**取消**：Python 用 `_SocketTracker` + `shutdown()` 打断阻塞 connect/handshake/recv（L470-480、L483-518）。Rust 两条路：

* HTTP：用 `reqwest` 时 `Client::builder().connect_timeout()` + 请求的 `AbortHandle`/`RequestBuilder::send()` 包一层 `tokio::select!`。若要复现"收到响应头之前也能取消"，abort 必须能中断 **connect + 握手**，`select!` 可以。
* WS：`Arc<TcpStream>` + 另一线程 `shutdown(Shutdown::Both)`；`TcpStream` 可 clone（不是真复制，是 handle）。这与 `_abort_socket` 等价，且能打断阻塞的 `read`。

**超时语义（容易写错）**：`response_timeout`（L163-165）给的是 **socket 级**超时：urllib 的 `open(timeout=)`（L596）与 `sock.settimeout`（ws:L97、ws:L131）都是"每次阻塞操作"的上限，**不是整个请求的总时长**。所以：

* reqwest 用 `ClientBuilder::read_timeout(Duration)`（读空闲）+ `connect_timeout`，**不要**用 `.timeout()`（那是整体超时）。
* 默认 `300000ms` → 300s，下限 `0.001`（L165）。WS 握手另有 `handshake_timeout=15.0`，实际 `ht = min(timeout, 15.0)`（ws:L92）。

**steer**：Python 是 `agent._steer = steer`（L394），界面线程调用它，`send_steer` 在 `lock` 下写 WS（L370-376），读线程用同一个锁改写状态（L405-448）。Rust 等价：

```rust
// provider 侧
let (tx, rx) = crossbeam_channel::unbounded::<String>();
host.set_steer(Some(tx));
// 读线程：ws.recv_json() 阻塞；steer 线程：ws.send_json(...)（SendHalf 在 Mutex 内）
// 主循环处理 response.steer.accepted/failed 时用 Mutex<WsState>
```

不要在 Rust 里把 `recv_json` 做成非阻塞轮询来"顺便"收 steer——那会丢失 `ws.L162-188` 对 ping/pong/分片的语义，且与 Python 的线程模型不等价。

### 1.9 跨格式转换的实现顺序

依赖是 DAG，按叶子→根实现，每层都能单独测：

```
_data_url (L168)   _text (L176)   _plain (L1389)   _OTHER_URL_IMAGE (L1371)
        \             |              /
         _anthropic_parts (L1396)   _responses_parts (L1451)
         _anthropic_id (L1375)            |
                    \                    /
                  to_anthropic (L1415)      to_responses (L1471)
                              \            /
                    responses_to_chat (L1512)  chat_to_responses (L1546)
                                    \        /
                                   convert (L1571)
```

要点：

* `_text` 与 `_plain` **必须是两个函数**（§4.4）。
* `to_anthropic` 的 `push`（L1421-1427）合并**相邻 assistant**；`role ∈ {developer, system}` 直接 append 一条 `{"role":"system","content": _plain(...)}`（L1444-1445），**不合并、不走 push**。
* `to_responses` 的 assistant 分支在遇到 `tool_use` 时**先 flush 已有 texts 再 append function_call**（L1487-1491）；循环结束再 flush 残余（L1492-1493）。
* `to_responses` 的 user 分支：`tool_result` 里的图片单独成一条 user message 跟在 output 后面（L1497-1504），文本部分 `_plain(rc)`。
* `_responses_parts` 的 base64 图片拼串（L1459）会产出字面量 `data:None;base64,None`（缺字段时）。要**逐字复现**（规格 §9.5 已提示）。
* `convert` 的 `src == dst` 返回**原引用**（L1573-1574）。Rust 用 `Cow<'a, [Value]>` 或 `enum Converted { Same(Vec<Value>), New(Vec<Value>) }`，别无条件 clone 大 transcript。
* `responses_to_chat` 依赖 `Chat::user`（L1535），所以 `convert` 需要一个 `Chat` 实例（零大小，无成本）。

### 1.10 落地里程碑（每步可独立验收）

| 里程碑 | 内容 | 验收 |
|---|---|---|
| M0 | `jsonpy`（A/B/C 三模式、转义器、大整数、任意精度） | 与 Python 逐字节比对 30 条 fixture |
| M1 | `sse.rs` + `LineSplitter` | 表 2.2 的 S1-S5 行 |
| M2 | Responses 非流式（body/send/check_json_reply） | 请求对账 L1 + 场景 N1/N3/N4 |
| M3 | Responses 流式（read_stream + listener） | 场景 N1、T1、E1-E3 |
| M4 | Chat（`_chat_*`、body、usage、read_stream、from_json、stream_options 重试） | 场景 C1-C6 |
| M5 | Anthropic（params、cache_points、relay + accumulator、send） | 场景 A1-A4 |
| M6 | convert（四个函数 + `_anthropic_id`） | 跨格式往返 fixture（Python 侧 `test_transcripts_convert_between_responses_and_messages` 的输入） |
| M7 | WS（握手/帧/steer/回退） | 场景 W1-W4 |
| M8 | calltrace（Trace/Reader/check） | 场景 X1-X3 |

---


### 1.11 0.1.4 的 provider 增量（实现前先读）

- **Copilot**：`providers.py:1532-1578`，`Copilot(Chat)`，`name="copilot"`，`api_base="https://api.githubcopilot.com"`，
  走 `freehand.runtime.copilot.Bridge` 子进程协议（`call` / `login` / `logout` / `models`），body 形状是
  `{model,prompt,items,tools,effort}`；自定义 endpoint/auth/request_extra/max_output_tokens 直接 400。
- **Google Vertex**：`Anthropic.params` 的 `api_base` 若是
  `https://aiplatform.googleapis.com/v1/projects/<p>/locations/<l>`，`anthropic_client(..., google=True)` 用
  `AnthropicVertex(access_token, project_id, region)`；Chat 的 Vertex 预设用同一 ADC token。
- **Anthropic wire**：`messages = materialize_images(joined_results(sendable(items)), workdir)`；`effort none/off`
  → `thinking={"type":"disabled"}`。
- **`_chat_effort`**：补 `.mistral.ai` + `deepseek-v4`、`glm-5.2`、`minimax-m4` 三个分支（见 02 规格表）。
- **`Chat.send`**：`opencode.ai` 加 `x-opencode-session`。
- **UA**：`freehand/<VERSION>`。

## 2. 验证方案

### 2.1 假服务器

**不要**用 `axum`/`hyper` 的路由层：这套代码要求精确控制**原始字节**（半行切分、缺失 Content-Type、写到一半断开、分块延迟）。用一个手写 HTTP/1.1 服务器（`tokio::net::TcpListener`，约 200 行）：

```rust
struct FakeServer {
    // 每个请求：按次序取脚本；记录原始请求
    script: Vec<ResponseScript>,
    requests: Arc<Mutex<Vec<RecordedRequest>>>,
}

struct RecordedRequest {
    method: String,
    path: String,               // 含 query，用于 Anthropic 的 ?beta=true 断言
    headers: Vec<(String, String)>,   // 保序保留
    body: Vec<u8>,              // **原始字节**，不是解析后的 Value
}

enum ResponseScript {
    Bytes { status: u16, headers: Vec<(String, String)>, body: Vec<u8> },
    Sse { status: u16, headers: Vec<(String, String)>, chunks: Vec<Chunk> },
    Drop { after_bytes: usize },                    // 写完 N 字节后直接关连接
    Stall { chunk: Chunk, stall_ms: u64 },          // 分块之间停
}

struct Chunk { bytes: Vec<u8>, delay_ms: u64 }
```

必备能力与理由：

| 能力 | 用来测 |
|---|---|
| 原样字节输出（`Vec<u8>`，不经过任何序列化） | 噪声/坏 JSON/自定义分隔符/超长 `data:` 行 |
| 逐 chunk 延迟 | `stream_idle_timeout_ms`（L163-165）与"空闲超时≠总时长" |
| `Drop { after_bytes }` | 流截断（T1-T3），模拟代理在上游失败后干净关闭 |
| 可省 `Content-Type` | L601 的 `("json" not in ctype)` 分支；`test_transport.py:198-215` 的真实案例 |
| `Content-Type: application/json` + SSE 体 | 反向分支：`stream=true` 但 ctype 含 json → 走 JSON 分支 → `json.loads` 失败 |
| 记录**原始 body 字节** | 请求对账 L2（见 §3）与 `Content-Length` 断言 |
| 记录连接次数 | 重试/`stream_options` 二次发送（L896-900） |
| `status` + 自定义 `Retry-After` | 429/500 场景；数字、"Wed, 21 Oct 2015 07:28:00 GMT"、`abc` |
| WS 模式：`refuse(status)` | 握手拒绝（`tests/fake_ws.py:41` 的 `refuse` 参数）；101 后发帧脚本 |

WS 假服务器直接照 `tests/fake_ws.py:40-139` 的结构移植：`GET` 返回 101 + `Sec-WebSocket-Accept`，然后按脚本发**未掩码**帧（服务端帧不需要 mask，`_send` 也只 mask 客户端帧，ws:L147）。

### 2.2 逐场景测试表

脚本列写的是"字节要点"，全部可用上面的 `ResponseScript` 表达。错误文案是**逐字**要求（`Display` 输出）。

#### Responses（N = 正常，T = 截断，E = 流内错误）

| # | 场景 | 输入字节脚本要点 | 期望结果 / 错误文案 | 断言方式 |
|---|---|---|---|---|
| N1 | 正常完成 | `data: {"type":"response.created",...}\n\n` + 每条 item 一个 `response.output_item.done`（`output_index` 乱序给 2,0,1）+ `response.completed` 带 usage | `Value`；`output` 按 index 升序（L113-114）；`status=="completed"` | 深度比较 + 单独断言 `output[0]` 是 index 0 的 item（不要用 HashMap 比较掩盖顺序） |
| N2 | 只有 `[DONE]` 无 `completed` | `data: [DONE]\n\n` | `Err(StreamInterrupted)`，文案 `the stream ended before response.completed` | `matches!` + `assert_eq!(e.to_string(), ...)`（L121） |
| N3 | 有 `completed` 有 `[DONE]` | completed 后跟 `[DONE]` | 正常（L111-115 先 return，后面的 `[DONE]` 不再读） | 结果正确；且用一个"`[DONE]` 之后全是坏字节"的脚本证明提前返回 |
| N4 | 非流式 JSON（`stream=false`） | 200 + `application/json` + 完整 response | 正常，走 `json.loads`（L608） | 断言假服务器收到的请求里 `stream==false` |
| N5 | 200 但 body 是 error | `{"error":{"code":"server_error","message":"x"}}` | `StreamFailure`，`code=="server_error"`，`body` 是 `json.dumps({"error": {...}})` | 断言 `.code`、`.body` 逐字、`Display` 以 `server_error: ` 开头（L54、L131-133） |
| N6 | 200 但 body 非对象 | `["a","b"]` | `StreamInterrupted`，文案 `the API returned list instead of a response object` | `type(data).__name__` 映射表：`list→list`、`str→str`、`int→int`、`bool→bool`、`null→NoneType`（L130） |
| N7 | 200 但未完成 | `{"status":"in_progress","output":[]}` | `StreamInterrupted`，文案前缀 `the API returned an unfinished response: ` + 前 500 字符（默认分隔符） | 断言前缀 + 总长 ≤ 前缀长+500；用中文 body 验证 `\uXXXX` 转义（L135） |
| T1 | 流截断（缺 completed） | 两条 `output_item.done` 后直接断开 | `StreamInterrupted`，**已收的 item 必须丢弃**（不能进 transcript） | 断言 err 类型；再断言调用方未把任何 item 写入（集成测试） |
| T2 | 半行截断 | `data: {"type":"response.output_item.do`（无 `\n\n`）后断开 | 该行不构成事件；无 completed → `StreamInterrupted` | 同 T1；另用一个"半行 + 完整下一条"的脚本证明**不会**把两条粘成一条 |
| E1 | 流内 `error` 事件 | `data: {"type":"error","code":"x","message":"m"}\n\n` | `StreamFailure{code:"x"}`，`body` 是**原始 data 串**（L120；不是重新 dumps） | 断言 `.code=="x"` 且 `.body == 原始串`（含空格差异） |
| E2 | `response.failed` | `data: {"type":"response.failed","response":{"error":{"code":"y","message":"m"}}}\n\n` | `StreamFailure{code:"y"}`，`body == "{\"error\": {\"code\": \"y\", \"message\": \"m\"}}"`（**默认分隔符**） | 断言 `.body` 逐字节（L117-118） |
| E3 | 流内 `error` 带 `retry_after_ms` | `data: {"type":"error","code":"x","error":{"retry_after_ms":1500}}` | `StreamFailure.retry_after == Some(1.5)` | 断言数值；再用 `_post` 场景断言"头里的 Retry-After 只在 retry_after 为 None 时才补"（L604-607） |
| H1 | HTTP 429 | 429 + `Retry-After: 0` | `HTTPStatusError{status:429, retry_after:Some(0.0)}`，`Display=="HTTP 429"` | `assert_eq!(e.to_string(), "HTTP 429")`（L143-144） |
| H2 | HTTP 500 | 500 + 无 Retry-After | `HTTPStatusError{status:500, retry_after:None}` | `matches!` + body 是原始错误体（`decode replace`，非法 UTF-8 变 `�`） |
| H3 | Retry-After 是 HTTP-date | `Retry-After: Wed, 21 Oct 2015 07:28:00 GMT` | `Some(0.0)`（过去 → `max(0.0, …)`） | 断言 `Some(0.0)`（L157-160） |
| H4 | Retry-After 是垃圾 | `Retry-After: abc` | `None`（`parsedate_to_datetime` 失败） | `is_none()` |
| H5 | Retry-After 是 `inf` | `Retry-After: inf` | `None`（`math.isfinite` 假，L160） | `is_none()` |
| S1 | 空流 | 200 + `text/event-stream` + 立即关闭 | `StreamInterrupted`，`the stream ended before response.completed` | 同 N2 |
| S2 | 无 Content-Type 的 SSE | 200，**不发** Content-Type，发完整 SSE 体 | 正常（L601 第二分支） | 结果正确（`test_transport.py:198` 的真实案例） |
| S3 | SSE 分块边界 | 同一事件拆成 `b'data: {"type":"respo'` + `b'nce.completed",...}\n\n'`；`\r\n\r\n` 与 `\n\n` 混用 | 正常 | 断言事件被拼回（LineSplitter 单测 + 集成） |
| S4 | 注释与多行 data | `: keepalive\n` + `data: {"a":\ndata: 1}\n\n` | 注释忽略；多行 data 以 `\n` 拼接后**解析失败被跳过**（L102-105） | 断言不 panic、不中断 |
| S5 | 坏 JSON 行 | `data: not-json\n\n` | 跳过（`continue`，L104-105） | 断言继续读到后面的 completed |

#### Chat

| # | 场景 | 字节要点 | 期望 | 断言 |
|---|---|---|---|---|
| C1 | 正常流 + 分片 tool_calls | 首 chunk `index:0,id:"call_1",function.name:"ba",arguments:'{"com'`；次 chunk `index:0,function.name:"sh",arguments:'mand":"ls"}'`；然后 `finish_reason:"tool_calls"`；`usage` 单独一块；`[DONE]` | `output.tool_calls[0].function.name=="bash"`、`arguments=='{"command": "ls"}'`、`id=="call_1"` | 深度比较 + 三个字段分别断言（`test_provider_conformance.py:59-61` 同款） |
| C2 | vendor 字段 | tool_call 带 `extra_content.google.thought_signature`，分两 chunk 都带 | 合并成 `{"extra_content":{"google":{"thought_signature":"sig-xyz"}}}` | 断言嵌套值（L987-992） |
| C3 | 无 `[DONE]` 但有 finish | 无 `[DONE]`，最后一块 `finish_reason:"stop"` | **正常完成**（L994 只在两者都缺时报错） | 断言 `status=="completed"`，且**不**返回 Err |
| C4 | 无 `finish_reason` 也无 `[DONE]` | 只有 content delta | `Err(StreamInterrupted)`，`the stream ended before its final chunk` | 逐字断言（L995） |
| C5 | 缺 usage | 无 `usage` 块 | `usage` 是全 0 结构，**且 `cost_usd` 不存在** | 断言四个数字都是 0；断言 `get("cost_usd").is_none()`（L925-939） |
| C6 | usage 整块替换 | 先 `{prompt_tokens:100}`，后 `{}`（空 dict），再 `{prompt_tokens:200}` | 最终 200（空 dict falsy 不覆盖，L961-962） | 断言 `input_tokens==200`；再补一个"只有空 dict"的用例断言保持前值 |
| C7 | `stream_options` 被拒 | 第一次 400 + body 含 `stream_options`；第二次成功 | 恰好两次请求；第二次 body **无** `stream_options`；`_no_stream_options` 变 sticky | 断言 `requests.len()==2`、`requests[1]["stream_options"]` 不存在；第三次调用也不带（L896-900） |
| C8 | 服务端忽略 stream | 200 + `application/json` + 完整 chat JSON | 走 `from_json`（L906） | 断言 `output.role=="assistant"`、`status` 按 `finish_reason=="length"` 映射 |
| C9 | 缺 api_base | 不发请求 | `HTTPStatusError(400)`，body 是 `{"error": {"message": "openai-chat needs api_base, e.g. https://openrouter.ai/api/v1"}}` | 逐字断言（L882-884，注意默认分隔符的空格） |
| C10 | 空流 | 200 + 立即关闭 | `Err(StreamInterrupted)`（`the stream ended before its final chunk`） | 同 C4 |

#### Anthropic

| # | 场景 | 字节要点 | 期望 | 断言 |
|---|---|---|---|---|
| A1 | 正常完成 | 完整 `message_start` → `content_block_start/delta/stop` → `message_delta` → `message_stop` | `output` = content blocks；`status=="completed"`；`usage.input_tokens == input + read + written` | 断言三项相加（L1335）：给 `input=100, cache_read=850, cache_creation=50` → 1000（`fake_providers.py:68` 的值） |
| A2 | 截断（无 message_delta/message_stop） | 与 A1 相同但去掉这两条（`fake_providers.py:77-81` 的 `("cut", ...)`） | `Err(StreamInterrupted)`，`the stream ended before message_stop (no stop_reason)` | 逐字断言（L1323）；并断言**没有任何 content block 进 transcript**（`test_upstream_faults.py:32-33` 同款） |
| A3 | `max_tokens` | `message_delta` 带 `stop_reason:"max_tokens"` | `status=="incomplete"`，`incomplete_details=={"reason":"max_tokens"}` | 断言两个字段（L1330-1332） |
| A4 | `refusal` | `stop_reason:"refusal"` + `stop_details` | `refusal==stop_details`；`incomplete_details.reason=="refusal"` | 断言；无 `stop_details` 时 `refusal=={"type":"refusal"}`（L1333） |
| A5 | 缺 usage | 无 `usage` | 全 0（`input_tokens==0`），`reasoning_tokens` **恒 0** | 断言（L1335-1338） |
| A6 | 非 text/thinking 的 delta | 例如 `input_json_delta`（tool_use 的 partial_json） | **只**调 `check_cancel()`；不转发、不累积（L1354-1355；accumulator 由 Rust 自己做） | 断言事件序列里没有 `output_text.delta`，且 tool_use 的 input 由 accumulator 正确拼出 |
| A7 | 缺 token | 不发请求 | `HTTPStatusError(401)`，body `{"error": {"type": "authentication_error", "message": "set ANTHROPIC_API_KEY"}}` | 逐字断言（L1277-1279） |

#### WS 与 calltrace

| # | 场景 | 脚本 | 期望 | 断言 |
|---|---|---|---|---|
| W1 | WS 成功 | 101 → 事件流（completed） | 走 WS，`_last_transport=="websocket"`，HTTP 路径**未**被调用 | 假服务器 `http` 列表为空、`creates.len()==1`；`result._steered==[]` |
| W2 | WS 握手 400 → 回退 | `GET` 返回 400 | `fallback_http` 调用一次，然后 HTTP 成功 | 断言 `http.len()==1` 且结果正常；`fallback_http` 文案 `WebSocket mode refused (HTTP 400).`（L323） |
| W3 | WS 握手 429/500 → 转 HTTPStatusError | `GET` 返回 429 | **不回退**，直接 `HTTPStatusError(429)` | 断言 `http.is_empty()`（L321-322） |
| W4 | WS 连接失败 | 端口关闭 | `fallback_http` + HTTP 路径；`detail` 前缀 `WebSocket connection failed (` | L324-327；注意先调 `check_cancel` |
| W5 | steer 链路 | 第一个 response `hold`，收到 `response.steer` 后结束并续接 | `_steered` 含插话文本；`output` 里插入 `user` message；前一条 response 走 `account` | 断言 `_steered`、`output` 顺序（L414-437）；`test_steering.py` 为蓝本 |
| W6 | steer 后以 tool_call 结束 | 续接的 response 以 function_call 结束 | 停止读，剩余 steer 留在 inbox（`_steered` 不含它） | 断言 `_steered` 长度（L443-448） |
| X1 | trace 重建逐字节 | 跑一次完整调用后用 `Reader` | `check(n)==true`，且 `Reader.body(n)` 的 A 模式序列化 == 服务器收到的原始字节 | 断言 `json.dumps(body(n)).encode() == recorded.body`（`test_calltrace.py:54-55` 同款） |
| X2 | keep/add 增量 | 连发两次，第二次仅在末尾加 item | `keep == 上次 items`，`add` 只有新增 | 断言两个字段（ct:L96-108） |
| X3 | 坏行容忍 | 往 `requests.jsonl` 追一行半截 JSON | `Reader` 初始化不 panic，忽略该行 | ct:L133-143 |

### 2.3 fixture 布局

```
tests/fixtures/sse/
  responses/normal.sse          # 原始字节，.sse 文件直接喂给 read_stream
  responses/no_completed.sse
  responses/error_event.sse
  responses/failed_event.sse
  responses/split_lines.bin      # 刻意在 UTF-8 多字节/行中间断开
  chat/normal.sse
  chat/split_tool_calls.sse
  chat/no_done_with_finish.sse
  anthropic/normal.sse
  anthropic/cut_before_message_stop.sse
tests/fixtures/golden/
  requests/<case>.json           # Python 端采到的 "默认分隔符 + ensure_ascii" 字节，按 §3 采集
  transcripts/<case>.json        # 输入 transcript
```

**fixture 由 Python 侧生成**（跑 `freehand` 的假服务器并 dump 原始字节），这样"原样"的基准就是真源码，而不是我们对源码的理解。生成脚本不进 Rust 仓库的 CI 依赖（一次性、结果入库）。

`.sse` 文件用 `include_bytes!`，测试里按**任意切分点**（1 字节步进）重新喂一遍，专门打 LineSplitter——这是 Python 测试没覆盖、但 Rust 自己实现行切分必须覆盖的。

### 2.4 断言助手

建议三个小函数，避免每个用例重复：

```rust
fn assert_interrupted(err: ProviderError, exact: &str) // matches! + to_string 相等
fn assert_failure(err: ProviderError, code: Option<&str>, body: &str)
fn assert_status(err: ProviderError, status: u16, retry_after: Option<f64>)
```

以及**事件序列断言**：`on_stream` 记录成 `Vec<(String, Value)>`，与期望序列整体比较（Chat 的 `reasoning_summary_part.added` / `.done` / `output_item.done` / `response.completed` 四类收尾事件只在流式路径出现，见 §4.3 的后果）。

---

## 3. 请求对账

### 3.1 三个级别

| 级别 | 比什么 | 用途 | 门槛 |
|---|---|---|---|
| **L0 语义** | `Value` 深度相等（对象键序忽略，数组顺序**必须**比） | 每次改动都跑 | 全绿 |
| **L1 字节** | HTTP 原始 body 字节 | 验证 A 模式序列化、字段插入顺序、剥 `id`、`deployment` | 只对"纯 ASCII 且无浮点"的 fixture 要求 |
| **L2 全量** | header 集合 + 原始字节 + 请求次数 | 发布前一次性 | 差异逐条归因（3.3） |

### 3.2 允许不同的字段（白名单，逐条有依据）

| 项 | 差异来源 | 处理 |
|---|---|---|
| `User-Agent` | Python `urllib` 发 `Python-urllib/3.x`；`reqwest` 发 `reqwest/x.y` | **必须显式对齐或从对账中剔除**。若要"原样"，Rust 侧固定成 `Python-urllib/3.<minor>` 会把版本写死；建议对账时忽略此项，并在文档里记录 |
| `Accept-Encoding` | urllib 默认不发（或 `identity`）；reqwest 默认 `gzip` 且**自动解压** | **必须关掉压缩**（`.no_gzip()`）或至少对齐 header，否则响应字节与解码路径都不同 |
| `Connection` | urllib 每个请求新建连接（不池化，L521-548 的 opener 也是每次构造）；reqwest 复用连接池 | 忽略该头；但连接复用会改变"取消打断 connect"与代理测试的形态，测试里显式 `pool_max_idle_per_host(0)` 更接近 Python |
| `Host` | 同（含端口） | 必须一致；假服务器用固定端口即可 |
| `Content-Length` | 由 body 字节数派生 | 若 L1 全绿则自动一致 |
| `Session_id` 头的 UUID 形式 | 由 session_id 派生（L313） | 固定 session_id fixture 后应完全一致 |
| `Sec-WebSocket-Key` / 帧 mask | 随机（ws:L102、ws:L140） | WS 对账只比**解码后的 JSON**，不比帧字节 |
| trace 的 `ts`、`n`、`latency_s` | `time.time()`、次数 | 忽略；`sha` 与 `frame` 仍要一致 |
| `StreamFailure.body` 里 SSE 的原始 data | 服务端字节（我们控制） | 若 fixture 相同则必须一致 |
| 浮点字面量 | Python repr vs ryu（`1e+20` vs `1e20`） | 开 `arbitrary_precision` 后**透传场景**一致；**我们自己算出来的浮点**（目前只有 `cost_usd`、`retry_after`、`ts`）才需 Python 风格 formatter |
| 超 `u64` 的整数 | serde 默认降 f64 | `arbitrary_precision` 后一致；否则 `123456789012345678` 会被改写 |

### 3.3 对账流程

1. **造同一个输入**：固定 `session_id`、`api_base=http://127.0.0.1:<port>`、`model`、`prompt`、`tools`、`items`。Python 与 Rust 各自从同一份 `transcript.json` + `config.json` 起跑。
2. **采集**：假服务器把 `(path, headers, body_bytes)` 落成文件（Python 侧 `tests/fakes.py:84-90` 已经在做 `srv.requests/headers/paths`，加一行 dump 即可）。
3. **归一**：
   * 删掉 §3.2 白名单项；
   * 把 `ts`/`n` 抹成占位；
   * body 解析成 `Value` 做 L0。
4. **diff 归因**：首个字节差异给 offset + 前后 40 字节上下文；L0 差异给 JSON path（`/input/3/id`）。建议直接引 `similar`/自己写 path diff。
5. **回归**：把 Python 采到的字节存 `tests/fixtures/golden/requests/`，Rust 测试逐个 `assert_eq!`（L1），CI 里不跑 Python。

### 3.4 常见差异 → 归因表

| 现象 | 根因 | 修法 |
|---|---|---|
| 请求体里中文变 `\u4e2d`，或反过来 | A/B 模式用错 | 检查该处走的是 `dumps_default` 还是 `dumps_compact` |
| 键顺序不同（`input` 跑到末尾） | 用 `BTreeMap`/`HashMap` 或 `swap_remove` | `preserve_order` + `shift_remove` |
| 多出 `"id": null` | 误把"缺失"当 `null` | 只有 L235 的 message 分支**故意**写 null；其他地方用 `if k in it` |
| `1e+20` vs `1e20` | 数字被 ryu 重排 | 开 `arbitrary_precision`，或对构造值用 Python formatter |
| `prompt_cache_key` 与 header 不一致 | 把 UUID 规范化形式写进了 `prompt_cache_key` | L299 用原串，L313 用规范形式 |
| Chat 少了 `stream_options` | `_no_stream_options` 泄漏到新会话 | 它是 agent 级粘性位（L872），测试间要新建 agent |
| `max_tokens` 参数名不对 | 只按 provider 分，没按 slug | L875 的 o1/o3/o4/gpt-5/gpt-6 分支 |

---

## 4. 最容易写错的 5 点（含后果）

### 4.1 两套（实为三套）JSON 序列化混用

**错法**：全程用 `serde_json::to_string`（紧凑、不转义非 ASCII），或全程用带空格的 pretty。

**后果**：
* 请求体字节与 Python 不同 → `Trace.sha`（ct:L101）与 `Reader.check`（ct:L175-176）**永远 false**，"逐字节重建"这个核心保证失效；
* `check_json_reply` 的截断串（L135）、`StreamFailure` 的 body（L54、L118）、Chat 缺 api_base 的错误体（L883）都与 Python 文案不同 → 模型看到的错误、以及 agent 层基于文本的判定（如 L896 的 `"stream_options" in exc.body`）可能失效；
* 反向错（把 blob 写成 A 模式）：blob 的哈希（ct:L84-91）与 `put` 的"同值同哈希"契约破坏，去重失效、trace 体积膨胀，且 `frame` 的紧凑性假设（ct:L47 注释）被打破。

**验收**：M0 的 30 条 fixture 逐字节；`Reader.check` 全绿（X1）。

### 4.2 usage 三套缓存口径当成一套

**错法**：写一个 `map_usage(u)` 给三个 provider 共用。

**后果**（数字直接错，且不会被任何"格式"测试抓到）：
* **Responses**：`input_tokens` **已含** cached（规格 L16-18）；再加一次 `cached_tokens` → 缓存命中时输入量翻倍，成本/上下文窗口计算全偏高。
* **Chat**：`prompt_tokens` **已含** cached（L931 直接取），`cache_write_tokens` 单独从 `prompt_tokens_details` 取（L929）；回退字段是 `prompt_cache_hit_tokens`（L928）——很多兼容服务只给后者。
* **Anthropic**：`input_tokens` **不含** cache 读写，必须 `input + cache_read + cache_creation`（L1335）；漏加会让"上下文占用"显示偏小，缓存命中时尤其明显（`fake_providers.py:68` 就是 100/850/50 → 1000）。
* 附带：`or` 链把 0 与缺失视为同义（L928、L931），Rust 的 `Option` 要照搬，否则"服务端给 0"会变成"保留旧值"。

**验收**：A1、C5、C6、N1 各一条；再补一条"三家同一原始 usage 数字 → 归一化后不同"的对照测试。

### 4.3 流结束判定不对称

**错法**：抽一个 `finish_stream()` 给三家共用，或"没收到终止事件就报错"。

**后果**：
* Responses：必须看到 `response.completed`/`response.incomplete`（L111-115）；**即使收到 `[DONE]` 而没看到 completed，也要报** `StreamInterrupted`——因为 `break` 之后落到 L121。写成"有 `[DONE]` 就算完成"会把截断的流当成正常回复存进 transcript（真实事故形态：`test_transport.py:102-124` 的用例就是为此存在）。
* Chat：`[DONE]` **或** `finish_reason` 任一即可（L994）；写成"必须 `[DONE]`"会把大量只给 `finish_reason` 的兼容服务判失败；写成"必须 `finish_reason`"会把只给 `[DONE]` 的判失败。
* Anthropic：`stop_reason` 必须存在（L1318-1323）。SDK 会把截断流"装配成功"（没有异常），漏判就会把**没有签名的 thinking 块**存进 transcript，之后每次请求都 400（`test_upstream_faults.py:37-64` 的真实事故）。
* 另外三个"收尾事件"（`reasoning_summary_part.done` / `output_item.done` / `response.completed`，L996-999）**只在 Chat 流式路径发**，非流式 `from_json` 不发；漏发会让 UI 永远停在"生成中"。

**验收**：N2、N3、C3、C4、A2 五行。

### 4.4 `_text` 与 `_plain` 合并

**错法**：认为是同一个"把 parts 拼成字符串"的工具。

**后果**：
* `_text`（L176-179）**只认** `text` / `output_text`，且 `p.get("text","")` 不做 `str()`、不做 `or ""`；`_plain`（L1389-1393）认 `text/input_text/output_text`，且 `str(p.get("text") or "")`。
* 用在 `Responses.digest`（L237，`_text`）与 `to_anthropic`/`responses_to_chat`/`chat_to_responses`（`_plain`）两处，合并任一方向都会改**模型实际看到的文本**：
  * 用 `_plain` 替 `_text`：Resume 时 `input_text` 也会被算进助手回复文本 → 回复文本里混入用户/系统文本；
  * 用 `_text` 替 `_plain`：跨格式转换时 `input_text` 被丢弃 → **用户消息变空**（`chat_to_responses` 的 user 分支、`to_anthropic` 的 system 分支都直接受影响），且 `text` 为数字时会 panic（`join` 遇到非 `&str`）。
* 顺带一个更隐蔽的：`_plain` 的 `or ""` 让 `text=0` 变 `""`，`_text` 会保留 `0`。这类"falsy 语义"在 Rust 里必须显式写，不能靠类型系统。

**验收**：`_text` 与 `_plain` 各一组单元 fixture（含 `input_text`、`output_text`、空 text、数字 text），再加一条跨格式转换的 round-trip 断言"用户消息不为空"。

### 4.5 `calltrace` 的 `frame` 用"删键"而不是"占位"

**错法**：`frame` 构造时把 `key` 从对象里 `remove`，`Reader.body` 再 `insert` 回去。

**后果**：`frame` 里 `key` 的**位置**丢失。`remove` 之后键已不存在，`Reader.body` 再 `insert` 只能追加到对象末尾（`IndexMap::insert` 对已存在键保位置、对新键追加），于是 `reader.body(n)` 的 A 模式序列化与原始 `sent` 键序不同 → `sha` 不匹配 → `check(n)` **永远 false**，"逐字节重建"的整个卖点消失。（对照：Python 的 `{k: HOLE if k == key else v}` 是**值替换**、键位保留，所以 L171-172 的重新赋值不改顺序——我实测确认过 `check == True`。）

同时容易连带的两个错：
* `mark_cache_points`（ct:L55-65）必须**返回新 list 且不改入参**（`out = list(items)` 是浅拷贝，元素替换成 `{**out[i], ...}`），否则 trace 里存下打过点的 items，断点移动就会让"没变过的 item 看起来被编辑过"；`points` 为空时要返回**原引用**（ct:L58-59），Rust 用 `Cow`。
* `Trace.put` 的去重靠 `seen`（ct:L84-91），其哈希是对 B 模式文本算的；如果 B 模式实现有偏差（§4.1），去重失效且 `check` 失败。

**验收**：X1/X2；额外一条"`frame` 的键序 == 原 body 键序（去掉 HOLE 后）"的直接断言。

---

## 5. 规格未覆盖、需拍板的实现取舍

1. **Anthropic 没有 SDK，`?beta=true` 与 beta 头要手写**（规格 §15.3 已提升级项，但没给具体 header 集合）。实现时先用假服务器验证 `POST /v1/messages?beta=true` + `anthropic-version` + `anthropic-beta` 三个要素都在；`anthropic-version` 的值建议与 Python SDK 当前版本对齐并在测试里固定。
2. **Anthropic 的流聚合器**（`content_block_*` → 完整 content blocks + usage）规格没写，而 Python 由 SDK 提供（L1294-1296）。这是 Rust 必须新增的模块（1.6 末），也是 A1-A6 的被测对象。
3. **`Anthropic.send` 的 `ImportError → HTTPStatusError(400, "needs the anthropic package")`**（L1272-1276）在 Rust 里不存在对应条件。建议**删除该分支**，并在错误文案表里标注"Python 特有，Rust 不复现"；不要为了逐字而伪造一个不可达分支。
4. **`User-Agent` / `Accept-Encoding`**：Python 的 `freehand/<version>`（§3.2）要显式发送。若要求 L1 字节对账，必须固定；若只做 L0，建议显式设成 `None`（不发）以减少差异面。
5. **`type(data).__name__`（L130）与 `None → "None"`（L1459）** 是 Python 特有字符串。建议：前者实现一张 12 项的 JSON 顶层类型名映射（`object/dict/str/int/float/bool/list/null/NoneType`），后者**逐字复现** `"None"`（只影响一个极端转换路径，成本极低）。
6. **`agent._on_stream` 的实时性**（规格 §15.4）：建议用 `&mut dyn AgentHost` 而不是事件队列——事件队列会把"边收边显示"变成"收完再显示"，这会让 `stream_idle_timeout` 的意义与 UI 行为都变。
