# impl-core — `runtime/agent.py` 1–820 / `prompt.md` / `modelicons.py` / `brand.py` 实现手册

本文只回答两件事：**Rust 侧怎么原样写**、**怎么证明写对了**。规格层已由下列文档给出，本文不重复，只做引用与补缺：

| 已有文档 | 已覆盖 | 本文补什么 |
|---|---|---|
| [02-runtime-agent-loop.md](../docs/02-runtime-agent-loop.md) | `agent.py` 821–1854、`progress.py`、`shellenv.py` | 1–820 的常量、纯函数、错误处理 |
| [02-runtime-session-auth.md](../docs/02-runtime-session-auth.md) §4.0（:452–466） | `prompt.md` 全文、两个占位符、`load_prompt` 兜底 | 内嵌/落盘/渲染链路的字节级约束与验证 |
| [04-modules-extras.md](../docs/04-modules-extras.md) §10.3（:1189–1212） | `modelicons.py` 的解析顺序、HTTP 路由摘要 | 资源结构、加载时机、Rust 打包与体积取舍、逐函数用例 |
| [01-alignment.md](../docs/01-alignment.md) | 夹具机制、四级对齐、不可逐位对齐清单 | 逐函数测试用例表与断言方式 |

源码根：`E:\Agent\FreeHand\src\freehand`。行号均为 `read` 校验过的真实行号。所有英文文案是逐字原文。

> 关于"modelicons 完全没覆盖"：`04-modules-extras.md` §10.3 已有约 24 行规格摘要（数据结构、`icon_for` 四步、`svg()` 白名单、两条 HTTP）。本文不复述那些结论，只补它没有的：**文件级结构统计、懒加载时机、Rust 嵌入/压缩取舍、逐函数伪代码与用例**。

---

## 0. 范围与边界

### 0.1 本文件负责的符号（全部在 `agent.py` 1–820）

常量：`VERSION`(72)、`H`(73)、`RUNTIME_DIR`(74)、`RETRY_DELAY_S`(75)、`CONNECTION_RETRY_DELAY_S`(76)、
`NETWORK_ERRORS`(77)、`NON_RETRYABLE_CODES`(79–87)、`USAGE_LIMIT_CODE`(88)、`LONG_CONTEXT_ABOVE`(99)、
`PRICING`(100–159)、`DEFAULT_CONFIG`(193–267)、`TOOLS`(317)、`REQUIRED_ARGS`(379)、`NO_RESULT`(380)、
`UNPAIRED`(382–384)、`IMAGE_TOKENS_EST`(400)、`IMAGE_TYPES`(432)、`TEXT_TYPES`(433)、`VIEW_LABEL_CHARS`(434)、
`LOCAL_REFUSED_TRIES`(600)。

纯函数：`_per_million`(90)、`cached_pricing`(162)、`base_model`(179)、`tool_specs`(269)、`_tool_specs`(294)、
`now`(321)、`sha`(325)、`read_json`(329)、`write_json`(336)、`src_hash`(344)、`image_part`(370)、`image_mime` 实际在 `providers.py:171`（`agent.py` 只是 import）、
`invalid_arguments`(387)、`text_size`(403)、`estimate_tokens`(422)、`image_payload`(437)、`image_size`(446)、
`_edit_tokens`(469)、`viewed_images`(492)、`strip_image_parts`(518)、`strip_reasoning_items`(537)、
`dev_message`(545)、`user_message`(549)、`truncate_middle`(553)、`image_input_error`(574)、
`_connection_problem`(580)、`refused_here`(603)、`error_detail`(613)、`_innermost`(640)、`retry_delay`(657)、
`connection_failure`(661)、`network_error`(667)、`plan_signs`(681)。

异常类型：`ModelError`(563)、`Cancelled`(672)、`SessionBusy`(676)。

### 0.2 越界但必须一起看的点

- `Agent.load_prompt()`(905–917)：`prompt.md` 的**消费**在这里，虽然行号 > 820（`prompt.md` 是本文件范围）。
- `Agent.switch_api()`(919–943)：切换 provider 后**重新渲染** prompt，`{image_part}` 因此变化。
- `Agent.__init__`(699–754)：`cfg = dict(DEFAULT_CONFIG)` 的浅拷贝语义、`meta` 初值、`self.user` 取值。
- `Agent.tools` 属性(756–758)：与模块级 `TOOLS`(317) 的区别。

### 0.3 不在本文件负责（只给契约）

`providers.get/api_key/RESPONSES/FORMAT_NAMES`、`auth.Store/has_login/error_code/home`、`compaction.DEFAULTS/PROMPT`、
`progress.PROMPT`、`shellenv.filter_env`。见 [02-runtime-agent-loop.md](../docs/02-runtime-agent-loop.md) §0。

---

## 1. 实现蓝图

### 1.1 模块落点

沿用 `00-overview.md` 的划分，但把"有 IO"的函数从 core 挪走（`00-overview.md:94` 要求 core 无 IO）：

```
freehand-core
  pricing.rs      _per_million, PRICING, LONG_CONTEXT_ABOVE, base_model, lookup_pricing
  config.rs       DEFAULT_CONFIG（含 32 条 _doc）、compaction_defaults
  tools.rs        tool_specs, _tool_specs, TOOLS, REQUIRED_ARGS, NO_RESULT, UNPAIRED
  errors.rs       ModelError, Cancelled, SessionBusy, NON_RETRYABLE_CODES, USAGE_LIMIT_CODE
  retry.rs        retry_delay, connection_failure, network_error, refused_here, LOCAL_REFUSED_TRIES,
                  _connection_problem, error_detail, _innermost, image_input_error
  text.rs         truncate_middle, text_size, estimate_tokens
  image.rs        image_mime, image_part, image_payload, image_size, viewed_images, _edit_tokens,
                  strip_image_parts, strip_reasoning_items, ImageMeta
  json.rs         py_json_dumps（默认档）、py_json_dumps_indented（indent=1）、py_json_dumps_compact
  messages.rs     dev_message, user_message
  prompt.rs       内嵌 prompt.md 模板 + render(template, transcript_path, image_part)

freehand-session
  fsutil.rs       read_json, write_json, sha, src_hash（唯一有 IO 的实现）
  modelicons.rs   norm, base, build, index(lazy), _brand, icon_for, icons_for, svg, ModelIcons（读资源）
freehand-server
  icons.rs        GET/POST 路由；持有 OnceLock<ModelIcons>
freehand-runtime
  agent.rs        plan_signs（需要 providers + auth）、cached_pricing（需要 auth.home()）
freehand-tui
  ui/brand.rs     MARK/ALONG/NAME/SLOGAN/_SCALE, mark, slogan, banner
```

`plan_signs`/`cached_pricing` 依赖 `_providers`/`_auth`，放 core 会造成 core→providers 反向依赖，因此放 runtime；
core 只保留纯查找函数 `lookup_pricing(table, models_json, model)`。

### 1.2 类型建议

```rust
// 定价：每条目要么平铺，要么带长上下文分级（long_above 缺省 272_000）
pub struct Rates { pub input: f64, pub cached_input: f64, pub cache_write: f64, pub output: f64 }
pub enum RateSet {
    Flat(Rates),
    Tiered { base: Rates, long: Rates, long_above: i64 },   // long_above 缺省 LONG_CONTEXT_ABOVE
}
pub static PRICING: LazyLock<HashMap<&'static str, RateSet>>;   // 52 条，见 §1.4.1
```

```rust
// 配置：必须保序，且允许未知键透传（load_config 是浅合并）
pub type Cfg = serde_json::Map<String, serde_json::Value>;   // serde_json 需 preserve_order
pub fn default_config() -> Cfg;                              // 每次调用新构造，等价 dict(DEFAULT_CONFIG)
```

```rust
// 图标索引：只读、进程内一份
#[derive(Default)]
pub struct ModelIcons {
    pub version: String,
    pub catalog: String,
    pub icons: Vec<String>,                 // 99，已排序
    pub heads: Vec<String>,                 // 141，已排序
    pub models: HashMap<String, String>,    // 1252
    pub families: HashMap<String, String>,  // 340
    pub family_of: HashMap<String, String>, // 1982
    pub svg: HashMap<String, String>,       // 99，slug -> SVG 文本
}
```

```rust
// 消息项一律 Value（00-overview.md §3 的强制约束）
pub type Items = Vec<serde_json::Value>;

pub struct ModelError { pub status: i64, pub body: String, pub code: Option<String>, pub retried_s: f64 }
```

### 1.3 必须逐字保留的字符串

#### 1.3.1 `tool_specs("root")`（269–291）

`_tool_specs`(294–314) 先给一个四键 spec（`type,name,description,parameters`），`tool_specs` 再就地追加第四个属性并 append required。**输出对象键序**：
`type, name, description, parameters`；`parameters` 键序 `type, properties, required, additionalProperties`；
`properties` 键序 `command, timeout_s, description`（description 是追加在后的）；`required` 为 `["command","description"]`。

`description` 由三段字面量用 `+` 拼接（299–303），照抄后是（**注意 `2>&1 &` 与 `then` 之间是两个空格**）：

```
Run a bash command (bash -lc) as {user} in the workdir from config.json. Returns combined stdout+stderr and the exit code; the process group is killed after timeout_s seconds (default from config.json). For a job that should keep running, start it detached and log to a file: nohup CMD > LOG 2>&1 &  then read LOG later.
```

`parameters.properties.description.description`（275–288）是 970 字符，含两个非 ASCII：
U+2013 `–`（"5–10"）与 U+2192 `→`（"ls → 'List files...'"）。全文见附录 A.2（`repr` 可直接粘进 Rust 的 `concat!`）。

其余字面量：`"seconds before the command is killed"`(308)、`"command"`(307/310)、`"bash"`(298)、`"function"`(297)。

> 必须逐字，因为 `tool_specs` 是模型可见输入（`AGENTS.md` "What the model sees" 规则、`00-overview.md:146`）。
> `as {user}` 是运行时插值：`Agent.tools`(756–758) 用 `self.user`，`TOOLS`(317) 固定 `"root"`。

#### 1.3.2 `NO_RESULT`（380）

```
[harness] this tool call has no result: the agent process stopped before it returned
```

#### 1.3.3 `UNPAIRED`（382–384）

```
`tool_use` ids were found without `tool_result` blocks|No tool output found for function call|must be followed by tool messages responding to each|number of function response parts|not the same number of function calls and responses
```

编译时用 `(?i)` 前缀（原文 `re.I`）；反引号是字面量。

#### 1.3.4 `strip_image_parts` 的替换文案（529–530，跨两行拼接）

```
[harness] an attached image was removed because the API rejected it as invalid image data]
```

拼接点是 `"…invalid image "` + `"rejected it…"`，中间**一个空格**。

#### 1.3.5 三条 `invalid_arguments` 文案（390/393/396）

```
{name}: arguments must be a JSON object; nothing was run
{name}: missing or invalid argument(s) {", ".join(missing)}; nothing was run. Received: {json.dumps(args)[:500]}
bash: timeout_s must be a number of seconds; nothing was run
```

#### 1.3.6 `_connection_problem` 的六类文案（582–597）

```
the connection was cut before the reply was finished
the service did not answer in time
the connection was refused (is the service running at that address?)
the service's address could not be found (DNS); check the network or api_base
could not reach the service: {reason}
the connection failed ({type_name}: {exc})        # str(exc) 非空时
the connection failed                             # str(exc) 为空时
no details                                        # error_detail 的兜底
```

#### 1.3.7 `image_mime` 的四个返回值（359–366）

`image/png`、`image/jpeg`、`image/gif`、`image/webp`，不匹配返回 `""`。

#### 1.3.8 `prompt.md`（全文 7 行，1152 字节）

已有文档 [02-runtime-session-auth.md:452–466](../docs/02-runtime-session-auth.md) 贴了全文，本文只给**字节级锚点**：

- 长度 1152 字节，SHA-256 `aea7a9a804c2c1fa32fc42b90b36dd4cc49cc320afddf1f8ea624766e010802c`（实测，无 BOM，结尾一个 `\n`）。
- 占位符：`{transcript_path}` 出现 **2 次**（都在第 5 行内）、`{image_part}` 出现 **1 次**（同一行）。实际计数见附录 A.3。
- 空行位置：第 2、4、6 行是空行（即"段间恰好一个空行"）。

#### 1.3.9 `brand.py` 的行常量（14–30）

`MARK` 与 `ALONG` 是逐字符布局，含 braille（U+2800 区）与空格，**空格数就是排版**：

```
MARK  = ["   ⢰⠋⢳", "   ⢸ ⡼", "   ⣼⠞⠁", "⣠⠴⠚⣇⣠⠤⠖⠒⠂", " ⡴⢋⡇", " ⢧⡼"]
ALONG = ["   eca",   "   g 7",   "   i55",   "123wwxyzz",     " tvv",   " ro"]
WIDTH = 9   NAME = "Freehand"   SLOGAN = "Give the model a freehand!"
_SCALE = "0123456789abcdefghijklmnopqrstuvwxyz"
```

逐行长度（实测，MARK 与 ALONG 等长）：`6, 6, 6, 9, 4, 3`，`WIDTH = max = 9`（27）。

#### 1.3.10 `DEFAULT_CONFIG._doc` 的 32 条文案（226–267）

这 32 条是**模型/用户可见文档**（`config.json` 里每个键的自解释），必须逐字。不要从本文转抄——以源码为准，
这里只标出最容易漏空格的片段：

- `"reasoning_effort"`: `"low | medium | high: reasoning effort of every model call"`（` | ` 两侧各一空格）。
- `"provider"`: `"openai-responses | anthropic | openai-chat: the API, and the native format of transcript.json"`。
- `"request_max_retries"`: `"HTTP request retries (0-100, default 4)"`（连字符，不是 en dash）。
- `"stream_max_retries"`: `"stream reconnection retries per transport (0-100, default 5)"`。
- `"request_extra"`: 内嵌 JSON 示例 `{"reasoning": {"effort": "high"}}`（`": "` 有空格）。
- `"accounts"`: `"gateway prefix -> one account behind it, e.g. {\"gw-\": \"team-a\"}: gw-gpt-6-astra is requested as gw/gpt-6-astra@team-a (LiteLLM deployment names); null = the gateway picks"`。
- `"shell_environment_policy"`: `"Subprocess env filter: inherit (all|core|none), "` 后接
  `"ignore_default_excludes, exclude, include_only, set"`（源码跨两行，拼接处一个空格）。
- `"progress_updates"`: `"progress instructions and bounded silence reminders; interactive sessions default to true"`。

建议把 32 条整体存成 `const DOC_JSON: &str = r#"…"#;` 再 `serde_json::from_str`，避免手写 31 个键时错位；
但 `_doc` 的**键序**必须与 A.4 一致（`serde_json` 的 `json!` 按书写顺序，`preserve_order` 开启时保序）。

### 1.4 纯函数：签名、算法、行号

#### 1.4.1 `_per_million` / `PRICING`（90–159）

```rust
const fn per_million(inp: f64, cached: f64, write: f64, out: f64) -> Rates {
    Rates { input: inp / 1e6, cached_input: cached / 1e6, cache_write: write / 1e6, output: out / 1e6 }
}
```

**必须写除法，不能写十进制字面量。** `0.1 / 1e6` 与 `1e-7` 不是同一个 f64：

```
0.1/1e6  = 0x3e7ad7f29abcaf49  (1.0000000000000001e-07)
1e-7     = 0x3e7ad7f29abcaf48  (1e-07)                       ← 差 1 ulp
```

实测 `PRICING` 里有 **29 处**这种值（`cached_input` 居多，另有 `gpt-6-luna.input`、`gemini-2.5-flash-lite.input/cache_write/output`、`qwen3.8-flash.output`、`glm-5.output`、`mistral-large-4.output` 等），全清单见附录 A.1。Rust 编译器对 `const` 里的浮点除法按 IEEE-754 正确舍入，与 Python 逐位一致。

52 条键（100–159）：GPT 10、Claude 15、Gemini 7、DeepSeek 5、Kimi 4、Qwen 2、GLM 3、MiniMax 2、Mistral 1、gpt-oss 1、Grok 2。带 `long` 分级的 **14 条**（10 条 GPT + `claude-haiku-5-5`(123) + `gemini-2.5-pro`(133) + `minimax-m3`(151) + `grok-4.7`(156)）；其中 `long_above` 自定义的 4 条：`claude-haiku-5-5`=100_000、`gemini-2.5-pro`=200_000、`minimax-m3`=512_000、`grok-4.7`=200_000，其余用 `LONG_CONTEXT_ABOVE`=272_000(99)。

#### 1.4.2 `cached_pricing`（162–176）

```rust
// 纯函数部分放 core；读文件在 session/runtime
fn cached_pricing_in(data: &Value, model: &str) -> Option<RateSet> {
    let models = data.get("models")?.as_object()?;
    let bm = base_model(model);
    for key in [model.to_string(), bm.clone(), bm.to_lowercase()] {
        if let Some(entry) = models.get(&key).and_then(Value::as_object) {
            if let Some(p) = entry.get("pricing").and_then(Value::as_object) {
                return Some(rates_from_json(p));      // 注意：直接按 per-token 解释
            }
        }
    }
    None
}
```

- 文件路径 `_auth.home() / "models.json"`(165)；`OSError, ValueError` 一律吞掉(174)，返回 None。
- 查找键顺序是 `model` → `bm` → `bm.lower()`(170)，**第一个命中的 dict 直接返回**，不做合并。
- `pricing` 的字段是 per-token（与 `PRICING` 同口径），`cache_write` 可缺省。

#### 1.4.3 `base_model`（179–191）

```
name = str(model or "").split("@", 1)[0]          # 去 @account
slug = name.rsplit("/",1)[-1].split(":",1)[0]     # 去网关前缀与 :free/:latest
low  = slug.lower()
if low in PRICING: return low
for fam in ("claude-","gemini-","deepseek-","kimi-","qwen","glm-","minimax-","grok-"):
    i = low.find(fam); if i >= 0: return low[i:]  # 按 fam 列表顺序，首个"包含"即返回
return max((k for k in PRICING if low.endswith("-"+k)), key=len, default=slug)
```

三个反直觉点：

1. 返回 `low[i:]` 是**小写 + 含家族前缀**，不是 PRICING 的键本身（例如 `anthropic/claude-opus-4.5` → `claude-opus-4.5`，不是 `claude-opus-4-5`）。
2. 兜底返回 `slug` **原样大小写**（不是 `low`）。实测 `x-ai/grok-4.7-latest` → `grok-4.7-latest`。
3. `max(..., key=len)` 取**最长后缀匹配**；`endswith` 关系可能有多条（如 `-grok-4` 与 `-grok-4.7`），取长的。

#### 1.4.4 `tool_specs` / `_tool_specs` / `TOOLS`（269–317）

```
fn tool_specs(user: &str) -> Vec<Value> {
    let mut specs = _tool_specs(user);
    specs[0]["parameters"]["properties"]["description"] = object{type:"string", description: PARAM_DESC};
    specs[0]["parameters"]["required"].as_array_mut().push("description");
    specs
}
fn _tool_specs(user) -> Vec<Value> { /* 一个 bash spec，description 里插值 user */ }
static TOOLS: LazyLock<Vec<Value>> = LazyLock::new(|| tool_specs("root"));
```

**每次调用必须重新构造**：`tool_specs` 对返回的结构做就地修改，如果 `_tool_specs` 返回共享的 static，`required` 会无限追加。

#### 1.4.5 `now` / `sha` / `read_json` / `write_json` / `src_hash`（321–350）

```rust
fn now() -> f64 { /* time.time()，epoch 秒 */ }
fn sha(bytes: &[u8]) -> String { hex(sha256(bytes)) }          // 小写 hex
fn read_json(path, default) -> Value                            // 只把 NotFound 当 default
fn write_json(path, data) -> Vec<u8> {
    let raw = (py_json_dumps_indented(data) + "\n").into_bytes();  // indent=1, ensure_ascii=False
    let name = format!("{}.tmp", path.file_name().unwrap().to_string_lossy());  // 见下方说明
    let tmp = path.with_file_name(name);
    fs::write(&tmp, &raw); fs::rename(&tmp, path);                 // os.replace
    raw
}
fn src_hash(dir) -> String { /* 见下 */ }
```

- `write_json` 的临时路径是 `path.with_suffix(path.suffix + ".tmp")`(338)：`transcript.json` → `transcript.json.tmp`。
  **等价于在原路径字符串后追加 `.tmp`**；不要用 `Path::with_extension("tmp")`（会把 `transcript.json` 变成
  `transcript.tmp`）。对无扩展名路径，两者都得到 `x.tmp`。
- `read_json` 只捕 `FileNotFoundError`(332)；JSON 语法错误、权限错误向上抛（由调用方决定是否致命）。
- `src_hash`(344–350)：`sorted(src.rglob("*"))` 的文件（排除路径中含 `__pycache__`），依次 update
  `str(p.relative_to(src)).encode()` 与 `p.read_bytes()`；**路径串与内容之间无分隔符**。
  Windows 上 `relative_to` 的 `str()` 用 `\`，Linux 用 `/` → 同一份代码两平台 hash 不同。对账必须在同平台做。
- 排序语义是 `PurePath` 比较（按路径组件逐段），不是字符串排序；Rust 用 `PathBuf` 的 `Ord`（组件比较）才能对齐。

#### 1.4.6 `image_mime` / `image_part`（353–376）

```
png : data[0..8] == 89 50 4E 47 0D 0A 1A 0A        -> image/png
jpeg: data[0..3] == FF D8 FF                        -> image/jpeg
gif : data[0..6] in {"GIF87a","GIF89a"}             -> image/gif
webp: data[0..4]=="RIFF" and data[8..12]=="WEBP"    -> image/webp
else ""

image_part(data) = mime=="" ? None :
    {"type":"input_image", "image_url": format!("data:{mime};base64,{b64_std}"), "detail":"auto"}
```

`base64.b64encode` 是**带 `=` 填充的标准字母表**（375），不是 URL-safe、不是无填充。键序 `type, image_url, detail`。

#### 1.4.7 `invalid_arguments`（387–397）

```
if !args.is_object(): return format!("{name}: arguments must be a JSON object; nothing was run")
required = REQUIRED_ARGS.get(str(name)) or ()
missing = [k for k in required if !isinstance(args.get(k), str)]     # ★ 类型判定，不是存在性
if missing: return format!("{name}: missing or invalid argument(s) {missing.join(", ")}; nothing was run. Received: {json_dumps(args)[:500]}")
if name == "bash":
    t = args.get("timeout_s")
    if t is not None and !(isinstance(t,(int,float)) or (isinstance(t,str) and t.strip().isdigit())):
        return "bash: timeout_s must be a number of seconds; nothing was run"
```

必须照抄的语义（每条都实测过）：

| 输入 | 结果 | 原因 |
|---|---|---|
| `{"command": 123}` | 报 missing | 数字不是 `str` |
| `{"command":"ls","timeout_s":true}` | 合法 | Python `bool` 是 `int` 子类 |
| `{"command":"ls","timeout_s":" 12 "}` | 合法 | `strip()` 后 `isdigit()` |
| `{"command":"ls","timeout_s":"٣"}`（阿拉伯数字） | 合法 | `str.isdigit()` 认 Unicode Nd；随后 `int(float("٣"))`=3 |
| `{"command":"ls","timeout_s":"1e3"}` | 不合法 | `isdigit()` 为假 |
| `{"command":"ls","timeout_s":null}` | 合法 | `is not None` 才检查 |
| `["ls"]` | 报 not a JSON object | |
| `"nope"` 工具名 | 返回 None | 无必需参数，timeout_s 不检查 |

`Received:` 后是 **JSON 字符串**再截 500 字符（可能切断 `\uXXXX` 转义，产生半个转义序列）；不是按值截断。

#### 1.4.8 `text_size` / `estimate_tokens`（403–429）

```
text_size(value):
    images = 0
    strip(v):
        dict: if v["type"] in IMAGE_TYPES: images += 1; return {"type": v["type"]}
              else return {k: strip(x) for k,x in v.items()}          # 保序
        list: [strip(x) for x in v]
        other: v
    return (len(json_dumps(strip(value), ensure_ascii=False)), images)  # ★ 字符数，不是字节

estimate_tokens(t0, before, after):
    (b, bi) = text_size(before); (a, ai) = text_size(after)
    if t0 == 0 or b == 0: return (None, bi, ai)
    text = max(t0 - bi*1500, 0)                                       # IMAGE_TOKENS_EST(400)
    return (round(text * a / b + ai*1500), bi, ai)                    # round() -> int，ties-to-even
```

两个坑：
1. 图片只保留 `{"type": ...}`，**丢弃** `image_url`/`source`；计数发生在递归里。
2. 长度是 Python `str` 的字符数（`len(str)`），Rust 必须 `chars().count()`，不是 `len()`。

#### 1.4.9 `image_payload` / `image_size`（437–466）

```
image_payload(part):
    if part["type"] == "image":             # Messages
        src = part.get("source") or {}
        return str(src.get("data") or src.get("url") or "")
    url = part.get("image_url")             # Responses / Chat
    return str((url.get("url") if isinstance(url, dict) else url) or "")

image_size(payload):
    b64 = payload.split("base64,",1)[1] if payload.startswith("data:") else payload
    out = {"kb": len(b64)*3//4//1024}
    head = b64decode( b64[:87_384] + "=" * (-len(b64[:87_384]) % 4) )   # 只解前 87384 字符
       on ValueError: return out
    png : head[:8] magic and len>=24 -> w = head[16:20].big, h = head[20:24].big
    gif : head[:6] in {"GIF87a","GIF89a"} -> w = head[6:8].little, h = head[8:10].little
    jpeg: head[:3] == FFD8FF ->
          i=2; while i+9 < len(head) and head[i]==0xFF:
              marker = head[i+1]; length = head[i+2:i+4].big
              if 0xC0<=marker<=0xCF and marker not in (0xC4,0xC8,0xCC):
                  h = head[i+5:i+7].big; w = head[i+7:i+9].big; break
              i += 2 + length
    return out
```

- `kb` 用整数除法，四舍五入**不做**：4000 个 base64 字符 → 2。
- `b64[:87384]` 是**字符**切片，不是字节。
- JPEG 的 `i+9 < len` 是严格小于；`length` 含自身两字节。
- `payload.startswith("data:")` 为假时整串当 base64（可能是 URL，解码会失败 → 只返回 kb）。

#### 1.4.10 `_edit_tokens` / `viewed_images`（469–515）

```
_edit_tokens(value, out):
    str  -> out.push(("t", value))
    list -> 逐项
    dict -> if type in IMAGE_TYPES: out.push(("i", image_payload(v)))
            elif type in TEXT_TYPES and isinstance(text,str) and "content" not in v:
                 out.push(("t", text))
            else:
                 own = {k:v for k,v in v.items() if k != "content"}
                 kind = "u" if own.get("role")=="user" and own.get("type") in (None,"message") else "o"
                 out.push((kind, json_dumps(own, sort_keys=True, ensure_ascii=False)))
                 _edit_tokens(v.get("content"), out)
    None -> 忽略
    其他 -> out.push(("o", json_dumps(value)))          # ★ 这里没传 ensure_ascii=False
```

`TEXT_TYPES = (None, "text", "input_text", "output_text")`(433)。注意 488–489 的 `json.dumps(value)` **使用默认
`ensure_ascii=True`**，而 486 行用 `ensure_ascii=False`；两处不一致是原版现状，必须照抄。

```
viewed_images(before, after):
    a = tokens(before); b = tokens(after)
    had = {d for k,d in a if k=="i"}
    added = [d for k,d in b if k=="i" and d not in had]
    if not added: return None
    a = [t for t in a if t[0]!="i"]; b = [t for t in b if t[0]!="i"]
    i = 0; label = 0
    for t in b:
        if i < len(a) and t == a[i]: i += 1
        elif t[0] == "t": label += len(t[1])
        elif t[0] != "u": return None
    if i < len(a) or label > 400: return None        # VIEW_LABEL_CHARS(434)
    return [image_size(d) for d in added]
```

语义：**只允许**"新增图片 + 可选的 user 消息 + 短标签（总字符 ≤400）"这一种改动：
只删旧图不加新图 → `added` 为空 → None；删旧图同时加新图（换截图）→ 允许，只报新图尺寸；
其他结构改动（新增 `"o"` token、before 有未消耗 token）→ None。返回顺序是 `after` 中新增图片的出现顺序。

#### 1.4.11 `strip_image_parts` / `strip_reasoning_items`（518–542）

```
strip_image_parts(items):
    removed = 0
    for it in items:
        if not isinstance(it.get("content"), list): continue
        kept = []
        for part in content:
            if part.get("type") == "input_image":        # ★ 只认 input_image
                removed += 1
                kept.append({"type":"input_text", "text": IMAGE_STRIPPED_TEXT})
            else: kept.append(part)
        it["content"] = kept
    return removed

strip_reasoning_items(items):
    kept = [it for it in items if it.get("type") != "reasoning"]
    removed = len(items) - len(kept)
    items[:] = kept                                   # 原地替换
    return removed
```

`strip_image_parts` 只处理 `input_image`，不处理 Messages 的 `image` 或 Chat 的 `image_url`（与 `IMAGE_TYPES` 不同）——
调用方（providers 的 `strip_images`）负责其余格式。这是原版分工，不要"统一"。

#### 1.4.12 `dev_message` / `user_message`（545–550）

```
dev_message(text) = {"type":"message","role":"developer","content":[{"type":"input_text","text":text}]}
user_message(parts) = {"type":"message","role":"user","content":parts}
```

#### 1.4.13 `truncate_middle`（553–560）

```
if limit <= 0 or len(text) <= limit: return text        # limit<=0 = 不截断
head = limit // 2
tail = limit - head
removed = len(text) - head - tail
where = f"; full output: {full_path}" if full_path else ""
return text[:head] + f"\n…[{removed} chars truncated{where}]…\n" + text[-tail:]
```

- `limit`、`len`、切片全是 **Unicode 字符**（Python 3 `str`）；Rust 用 `chars()`。
- `head = limit/2` 向下取整，奇数时 `tail` 多 1 个字符。
- `full_path` 为 `None` **或空串**都省略 `where`（falsy）。
- 省略号是 U+2026 `…`，前后各一个 `\n`。

实测：`truncate_middle("中文字符串测试内容", 7, "/x/o.txt")` →
`"中文字\n…[2 chars truncated; full output: /x/o.txt]…\n测试内容"`（head=3 字符）。

#### 1.4.14 `ModelError`（563–571）

```
__str__ = f"HTTP {status}: {body[:2000]}" if status else body[:2000]      # status==0 无前缀
fields  = status:int, body:str, code=_auth.error_code(body), retried_s=0.0
```

`body[:2000]` 是**字符**截断；`code` 在构造时算一次。

#### 1.4.15 `image_input_error`（574–577）

```
re.search(r"input_image image_url normalization error|\binvalid_image(?:_[a-z]+)?\b|"
          r"\binvalid image\b|\bimage data\b.*\b(?:invalid|valid image|decode)\b", body, re.I)
```

返回 bool。用于"HTTP 200 但流内是图片校验错误"的网关。

#### 1.4.16 `_connection_problem`（580–597）

按类型分派，顺序敏感：`StreamInterrupted` → `TimeoutError/socket.timeout` → `urllib.URLError`（其 `reason`
再分 ConnectionRefused / gaierror / timeout / 其他）→ `ConnectionError, HTTPException` → 兜底 `str(exc)` 或 `"no answer"`。
Rust 侧用自己的错误枚举替代 isinstance 链，但**文案与顺序必须一致**。

#### 1.4.17 `refused_here`（603–610）

```
reason = exc.reason if isinstance(exc, URLError) else exc
refused = isinstance(reason, ConnectionRefusedError)
       or "connection refused" in str(exc).lower()
       or "errno 61"  in str(exc).lower()      # macOS
       or "errno 111" in str(exc).lower()      # Linux
host = urlparse(str(api_base or "")).hostname.lower()
return refused and (host in ("localhost","::1","0.0.0.0") or host.startswith("127."))
```

`api_base` 为空/None 时 `urlparse("")` 的 hostname 为 None → `""` → 不匹配。`LOCAL_REFUSED_TRIES = 3`(600)。

#### 1.4.18 `error_detail` / `_innermost`（613–654）

```
error_detail(body):
    text = (body or "").strip()
    try data = json.loads(text) except ValueError: data = None
    if isinstance(data, list) and data: data = data[0]              # 空列表不取
    if isinstance(data, dict):
        inner = data.get("error", data)                             # ★ 缺省是整个 data
        if isinstance(inner, str): return _innermost(inner)
        if isinstance(inner, dict):
            for key in ("message","detail","error_description"):
                if isinstance(inner.get(key), str) and inner[key].strip():
                    return _innermost(inner[key])
        if isinstance(data.get("detail"), str): return _innermost(data["detail"])
    title = re.search(r"<title>(.*?)</title>", text, re.I|re.S)
    if title: return title.group(1).strip()[:200]
    text = re.sub(r"\s+", " ", re.sub(r"<[^>]+>", " ", text)).strip()
    return text[:400] or "no details"

_innermost(message):
    start = message.find("{")
    if start >= 0:
        try inner, _ = JSONDecoder().raw_decode(message[start:]) except ValueError: inner = None
        if isinstance(inner, (dict, list)):
            deeper = error_detail(json.dumps(inner))
            if deeper != "no details" and not deeper.startswith("{"):
                return deeper
    return re.sub(r"\s+", " ", message).strip()[:400]
```

- `inner = data.get("error", data)`：**没有 `error` 键时把整个 data 当 inner**，于是 `{"message":"x"}` 走 `message` 分支。
- `_innermost` 的终止条件是"内层结果不以 `{` 开头"，防止 `{"a":{"b":...}}` 无限递归。
- `json.dumps(inner)` 用默认档（`ensure_ascii=True`、默认分隔符），再喂回 `error_detail`。
- 返回的文本最多 400 字符；HTML `<title>` 最多 200；两者都是字符数。
- `\s` 是 Python Unicode 空白（含 NBSP），Rust `regex` 的 `\s` 默认也是 Unicode 类，可对齐。

实测样例见 §2.2 表。

#### 1.4.19 `retry_delay`（657–658）

```
RETRY_DELAY_S(75) * 2 ** min(attempt, 32) * random.uniform(0.9, 1.1)
```

`attempt` 上限 32 防溢出；`random` 必须是可注入的随机源（测试用固定 seed）。骨架
`0.2 * 2^min(attempt,32)` 可逐位比，抖动只能区间断言（[01-alignment.md:106](../docs/01-alignment.md)）。

#### 1.4.20 `connection_failure` / `network_error`（661–669）

```
connection_failure(exc):
    cause = getattr(exc, "reason", exc)
    return isinstance(cause, (ConnectionError, socket.gaierror))
        or getattr(cause, "errno", None) in (ENETDOWN, ENETUNREACH, EHOSTUNREACH)

network_error(exc):
    return connection_failure(exc) or isinstance(exc, (URLError, TimeoutError, HTTPException, ssl.SSLError))
```

超时属于 network_error 但**不属于** connection_failure → 不进无限重连（02 文档 §6.4 的语义基础）。

#### 1.4.21 `plan_signs`（681–696）

```
if str(cfg.get("provider") or RESPONSES) != RESPONSES: return False
mode = str(cfg.get("auth") or "auto")
if mode != "auto": return mode == "chatgpt"
default = providers.get(RESPONSES)
if str(cfg.get("api_base") or default.api_base).rstrip("/") != default.api_base.rstrip("/"): return False
env = cfg.get("api_key_env")
if env and env != default.api_key_env and providers.api_key(str(env)): return False
return auth.Store().has_login()
```

`api_base` 是 falsy（None/""）时用 default；比较前两边都 `rstrip("/")`；`has_login()` 有磁盘 IO（属于 runtime）。

### 1.5 浮点与 JSON 序列化的精确处理

Python 侧存在**三套** JSON 档，混用会让字节、长度、sha 同时漂：

| 用途 | 调用 | 分隔符 | ensure_ascii | 缩进 | 结尾 |
|---|---|---|---|---|---|
| transcript / meta / config 落盘 | `write_json`(337) | 默认（indent 时逗号无尾空格） | **False** | `indent=1`（1 空格） | `+ "\n"` |
| 请求哈希 / 审计 blob / 错误信息 | `json.dumps` 默认 | `", "` / `": "` | **True** | 无 | 无 |
| 请求体（providers 紧凑档） | `separators=(",",":")` | `,` / `:` | False | 无 | 无 |

**`indent=1` 的精确字节**（实测）：

```
'{\n "items": [\n  {\n   "a": 1,\n   "b": [\n    1,\n    2\n   ]\n  }\n ]\n}\n'
```

即每层 1 空格，数组元素独立成行，`": "` 保留一个空格，对象/数组闭合符与父级同缩进。

**浮点文本格式**：

- Python `json.dumps` 用 `float.__repr__`（最短 round-trip），指数阈值：`<1e-4` 或 `>=1e16` 用科学计数，
  且指数**至少两位带符号**：`1e-07`、`1e+16`、`1.0000000000000001e-07`。
- Rust `serde_json` 用 ryu：最短 round-trip，但指数**不带前导零、不带 `+`**：`1e-7`、`1e16`。
- 因此**任何进入落盘/哈希的 f64 都不能直接用 serde_json 序列化**，必须自写 `py_repr_f64`：
  先用 ryu 得到最短数字串，再按 Python 规则重排指数（补零到 2 位、正指数加 `+`、`1.0` 保留 `.0`、`-0.0` 保留符号）。

**`round` 语义**：

- `round(x, 6)`（`meta.cost_usd`、`cost_usd` 日志）是**十进制**正确舍入 + ties-to-even，不是 `x*1e6` 后 `f64::round`
  （后者是远离零）。CPython 走 `dtoa` 做十进制转换，Rust 的 `{:.6}` 格式化在相同 f64 上通常一致，但 tie 规则
  必须实测（Rust 侧预期 ties-even；不可假设，见 §2.4）。
- `round(x)`（无 ndigits，`estimate_tokens`）返回 **int**，同样 ties-even：`round(0.5)=0`、`round(1.5)=2`、`round(2.5)=2`。
- `round(-0.5, 0)` 返回 `-0.0`，`json.dumps(-0.0)` 是 `"-0.0"`；而 `round(-0.5)` 返回 int `0`。两种调用不能混。
- `f"{x:.2f}"`（status line）与 `format!(..."{:.2}")` 在相同 f64 上应一致；`0.25 → "0.2"`、`0.75 → "0.8"`
  是 ties-even 的判定用例（实测 Python；Rust 待验证）。

**`ensure_ascii=True` 的转义**：非 ASCII 一律 `\uXXXX`（小写 hex），BMP 外字符用代理对；`/` 不转义；
控制字符用 `\n` `\t` `\r` `\b` `\f` 与 `\u00XX`。`serde_json` 不提供此模式，必须自己实现或在 provider 层后处理。

**整数与布尔**：`True/False` → `true/false`；`None` → `null`；Python `int` 无范围限制，`serde_json` 的 `i64/u64`
在超过 2^53 时行为不同（JSON 数字本身无精度语义，但 Python 可输出任意长整数，Rust 需 `arbitrary_precision` 或
按 `Value::Number` 的 `from_str` 保留）。

---

## 2. 验证方案

### 2.1 fixture 生成器（契约）

`01-alignment.md` §2 已定义 `tools/gen_fixtures.py`；本节只补本文件涉及的夹具与**浮点编码方式**。

```python
# tools/gen_fixtures.py（片段）
import json, hashlib, struct
from pathlib import Path
import sys; sys.path.insert(0, r"E:\Agent\FreeHand\src")
from freehand.runtime import agent as a
from freehand import modelicons, brand

OUT = Path("tests/fixtures")

def bits(x: float) -> str:
    return struct.pack("<d", x).hex()          # 小端 16 hex；Rust 用 f64::to_bits 比对

def f64(x: float) -> dict:
    return {"bits": bits(x), "repr": repr(x)}  # 双保险：位相等 + 可读

def dump(name: str, value) -> None:
    (OUT / name).write_text(json.dumps(value, ensure_ascii=False, indent=1) + "\n", encoding="utf-8")

def rate(v):                       # PRICING 条目递归：顶层四档 + long 子表
    return {k: (f64(x) if isinstance(x, float) else rate(x) if isinstance(x, dict) else x)
            for k, x in v.items()}

# CASES / NAMES 就是 §2.2 各表逐行转写，不手写期望
dump("version.json", {"version": a.VERSION, "long_context_above": a.LONG_CONTEXT_ABOVE})
dump("pricing.json", {k: rate(v) for k, v in a.PRICING.items()})
dump("base_model.json", [{"in": s, "out": a.base_model(s)} for s in CASES])
dump("tool_specs.json", {"root": a.tool_specs("root"), "alice": a.tool_specs("alice"),
                         "root_bytes": json.dumps(a.tool_specs("root"))})   # 默认档，逐字节
dump("default_config.json", {"config": a.DEFAULT_CONFIG,
                             "compact": json.dumps(a.DEFAULT_CONFIG),
                             "indented": json.dumps(a.DEFAULT_CONFIG, indent=1, ensure_ascii=False)})
prompt = (Path(a.__file__).parents[1] / "prompt.md").read_bytes()          # src/freehand/prompt.md
dump("prompt.json", {"text": prompt.decode("utf-8"), "sha256": hashlib.sha256(prompt).hexdigest()})
dump("truncate_middle.json", CASES)
dump("invalid_arguments.json", CASES)
dump("error_detail.json", CASES)
dump("estimate.json", CASES)
dump("image_size.json", CASES)
dump("icons.json", {"version": modelicons.index()["version"],
                    "catalog": modelicons.index()["catalog"],
                    "cases": [{"in": n, "out": modelicons.icon_for(n)} for n in NAMES],
                    "svg_sizes": {s: len(b) for s, b in modelicons.index()["svg"].items()}})
dump("brand.json", {"MARK": brand.MARK, "ALONG": brand.ALONG, "WIDTH": brand.WIDTH,
                    "NAME": brand.NAME, "SLOGAN": brand.SLOGAN, "SCALE": brand._SCALE})
```

注意 `prompt` 的路径：`a.__file__` 是 `runtime/agent.py`，`parents[1]` 才是 `src/freehand/`；
写成 `with_name("prompt.md")` 会指向不存在的 `runtime/prompt.md`。

- `--check` 用同样的生成函数与已存文件逐字节比较，不等则退出码 1（上游漂移告警）。
- **f64 一律存 bits**：JSON 文本里的 `1.0000000000000001e-07` 经 Rust `as_f64()` 解析后与原值位相等，但
  为排除解析器差异，再存 `bits` 做 `assert_eq!(x.to_bits(), u64::from_str_radix(bits,16))`。
- 字符串一律 `ensure_ascii=False` 写夹具（夹具是测试输入，不参与模型可见字节）；**模型可见字节**用另存的
  `tool_specs_bytes`（`json.dumps` 默认档的原始字符串）做逐字节断言。

生成器能直接跑（已实测）：

```powershell
$env:PYTHONPATH='E:\Agent\FreeHand\src'; python tools/gen_fixtures.py --check
```

### 2.2 逐函数用例表

下表"期望"列的英文/数字均来自**实跑 Python 原版**的结果，可直接当夹具种子；正式流程仍以 `gen_fixtures.py` 为准。

#### 2.2.1 `PRICING` / `_per_million` / `LONG_CONTEXT_ABOVE`

| 输入 | 期望 | 生成方式 | 断言 |
|---|---|---|---|
| `PRICING.len()` | 52 | `len(a.PRICING)` | `assert_eq!` |
| `gpt-6-astra` 四档 | `1e-05, 1e-06, 1.25e-05, 5e-05` | 夹具 | 4×bits 相等 |
| `gpt-6-astra.long` | `2e-05, 2e-06, 2.5e-05, 7.5e-05` | 夹具 | bits |
| `claude-haiku-5-5.input` | `1.0000000000000001e-07` = `0x3e7ad7f29abcaf49` | 夹具 | bits（**必须区分于 1e-7 的 …48**） |
| `claude-haiku-5-5.long_above` | 100000 | 夹具 | 整数相等 |
| `deepseek-v4.1-flash` | `1.5e-07, 3e-09, 1.5e-07, 6e-07` | 夹具 | bits |
| `grok-4.7.long_above` | 200000 | 夹具 | |
| `LONG_CONTEXT_ABOVE` | 272000 | 夹具 | |

#### 2.2.2 `base_model`（15 组，全部实跑）

| 输入 | 期望 |
|---|---|
| `gpt-6-astra` | `gpt-6-astra` |
| `gw-gpt-6-astra` | `gpt-6-astra` |
| `deepseek/deepseek-reasoner` | `deepseek-reasoner` |
| `my-gateway-claude-opus-5-5` | `claude-opus-5-5` |
| `anthropic/claude-opus-4.5` | `claude-opus-4.5` |
| `openai/gpt-5.2` | `gpt-5.2` |
| `gpt-6-astra@team-a` | `gpt-6-astra` |
| `us.anthropic.claude-sonnet-4-5-20250929-v1:0` | `claude-sonnet-4-5-20250929-v1` |
| `claude-opus-5-5:latest` | `claude-opus-5-5` |
| `acme-gpt-6.1-sol` | `gpt-6.1-sol` |
| `GW-CLAUDE-OPUS-5-5` | `claude-opus-5-5` |
| `qwen3.8-max` | `qwen3.8-max` |
| `x-ai/grok-4.7-latest` | `grok-4.7-latest` |
| `""` | `""` |
| `gpt-5` | `gpt-5` |

断言：字符串相等。生成：`base_model.json`。

#### 2.2.3 `tool_specs`（最高优先级，逐字节）

| 用例 | 期望 | 生成 | 断言 |
|---|---|---|---|
| `json.dumps(tool_specs("root"))` | 1675 字符，sha256 `c8edeccfa337ba7260339e3b7267b05713b45303522e2b31119970ac67b9476d` | 原版 | **整串相等**（先比整串，再 sha 定位） |
| 键序 | `type,name,description,parameters`；properties `command,timeout_s,description` | 原版 | 序列化字符串相等即覆盖 |
| `required` | `["command","description"]` | 原版 | 数组相等 |
| `as root` vs `as alice` | 只有 description 里一处不同 | 原版 | 唯一差异是 `as root` / `as alice` |
| `\u2013` / `\u2192` | 默认档 JSON 中为 `\u2013` / `\u2192` | 原版 | 逐字节 |
| `TOOLS == tool_specs("root")` | True | 原版 | 相等 |

#### 2.2.4 `DEFAULT_CONFIG`

| 用例 | 期望 | 断言 |
|---|---|---|
| 顶层键数 | 34（33 配置 + `_doc`） | 键集合相等 |
| `_doc` 键数 | 32，顺序见 A.4 | 键序相等 |
| `json.dumps(DEFAULT_CONFIG)` | 4744 字符 | 整串相等 |
| `json.dumps(DEFAULT_CONFIG, indent=1, ensure_ascii=False)` | 4858 字符 | 整串相等 |
| `compaction` | `{"enabled":false,"threshold_tokens":null,"reserve_tokens":16384,"keep_recent_tokens":20000}` | 结构相等 |
| 关键值 | `model=gpt-6-astra`、`provider=openai-responses`、`auth=auto`、`max_turns=1000`、`stream_idle_timeout_ms=300000`、`request_max_retries=4`、`stream_max_retries=5`、`unbounded_connection_retries=true` | 逐键 |

`DEFAULT_CONFIG` 里没有浮点数，因此没有 `repr` 风险；但 `_doc` 文案必须逐字（32 条，见 A.4）。

#### 2.2.5 `prompt.md`

| 用例 | 期望 | 断言 |
|---|---|---|
| 文件字节数 | 1152 | `assert_eq!` |
| SHA-256 | `aea7a9a804c2c1fa32fc42b90b36dd4cc49cc320afddf1f8ea624766e010802c` | 逐字节 + hash |
| 结尾 | 恰好一个 `\n`，无 BOM | 字节 |
| 渲染 | `replace("{transcript_path}", abs)` 与 `replace("{image_part}", provider_image_part)` **都要做**（互不包含，先后不影响结果） | 字符串相等 |
| 兜底 | 文件缺失 → 写入 `b"You are a coding agent.\n"`(910) | 字节 |
| progress | `cfg.progress_updates is True` 时追加 `_progress.PROMPT`(916–917) | 字符串相等；注意 `is True` 严格判定 |

#### 2.2.6 `truncate_middle`（7 组，实跑）

| text | limit | full_path | 期望 |
|---|---|---|---|
| `abcdef` | 0 | None | `abcdef`（limit<=0 不截） |
| `abcdef` | 6 | None | `abcdef` |
| `abcdefg` | 6 | None | `abc\n…[1 chars truncated]…\nefg` |
| `abcdefghij` | 6 | `/x/o.txt` | `abc\n…[4 chars truncated; full output: /x/o.txt]…\nhij` |
| `中文字符串测试内容` | 7 | `/x/o.txt` | `中文字\n…[2 chars truncated; full output: /x/o.txt]…\n测试内容` |
| `abcdef` | 5 | None | `ab\n…[1 chars truncated]…\ndef` |
| `abcdefg` | -1 | None | `abcdefg` |

断言：字符串相等（含 U+2026）。**不能**用字节长度断言，中文用例正是为此设计。

#### 2.2.7 `invalid_arguments`（11 组，实跑）

| name | args | 期望 |
|---|---|---|
| `bash` | `{"command":"ls"}` | None |
| `bash` | `{"command":123}` | `bash: missing or invalid argument(s) command; nothing was run. Received: {"command": 123}` |
| `bash` | `{}` | `bash: missing or invalid argument(s) command; nothing was run. Received: {}` |
| `bash` | `{"command":"ls","timeout_s":"abc"}` | `bash: timeout_s must be a number of seconds; nothing was run` |
| `bash` | `{"command":"ls","timeout_s":" 12 "}` | None |
| `bash` | `{"command":"ls","timeout_s":12.5}` | None |
| `bash` | `{"command":"ls","timeout_s":true}` | None |
| `bash` | `["ls"]` | `bash: arguments must be a JSON object; nothing was run` |
| `nope` | `{"command":"ls"}` | None |
| `bash` | `{"command":"ls","timeout_s":null}` | None |
| `bash` | `{"command":"ls","extra":1}` | None |

补充 Unicode 用例：`"٣"` → None（合法）；`"1e3"` → 错误文案；`""` → 错误文案。

#### 2.2.8 `error_detail` / `_innermost`（11 组，实跑）

| body | 期望 |
|---|---|
| `{"error": {"message": "boom", "type": "x"}}` | `boom` |
| `{"error": "plain string error"}` | `plain string error` |
| `[{"error": {"message": "google style"}}]` | `google style` |
| `{"message": "top message"}` | `top message` |
| `{"detail": "detail msg"}` | `detail msg` |
| `{"error": {"detail": "inner detail"}}` | `inner detail` |
| `<html><head><title>502 Bad Gateway</title></head><body>x</body></html>` | `502 Bad Gateway` |
| `<html><body><h1>oops</h1></body></html>` | `oops` |
| `{"error":"litellm.APIError: failed {\"error\": {\"message\": \"quota exceeded\"}} model group failed"}` | `quota exceeded`（走 `_innermost`） |
| `""` | `no details` |
| `not json at all` | `not json at all` |

断言：字符串相等。第 9 组是 `_innermost` 的关键覆盖；第 2 组覆盖"inner 是字符串"；第 4 组覆盖默认 inner=data。

#### 2.2.9 `text_size` / `estimate_tokens`

| 用例 | 期望 | 断言 |
|---|---|---|
| `text_size([])` | `(2, 0)`（`json.dumps([])` 长度 2） | 元组相等 |
| `text_size([{"type":"input_image"}])` | `(25, 1)` | 元组相等 |
| 100 字 user 文本 | `(186, 0)` | 元组相等 |
| 上例 + 一张图 | `(261, 1)` | 元组相等 |
| `estimate_tokens(0, before, after)` | `(None, 0, 1)` | Option/元组 |
| `estimate_tokens(1000, before, after)` | `(2903, 0, 1)` | 整数相等 |
| `estimate_tokens(5000, before, after)` | `(8516, 0, 1)` | 整数相等 |
| `estimate_tokens(1, [{"a":1}], [{"a":2}])` | `(1, 0, 0)` | 边界：a/b 比例 1 |

#### 2.2.10 `image_mime` / `image_part` / `image_size`

| 用例 | 期望 |
|---|---|
| PNG 8 字节魔数 | `image/png` |
| `FF D8 FF …` | `image/jpeg` |
| `GIF87a` / `GIF89a` | `image/gif` |
| `RIFF....WEBP` | `image/webp` |
| `<html>` | `""` |
| `image_part(png)` | `input_image`，`image_url` 以 `data:image/png;base64,` 开头，带 `=` 填充，`detail=auto` |
| `image_part(b"nope")` | None |
| 640×480 PNG | `{"kb":0,"w":640,"h":480}` |
| 4000 个 `A` | `{"kb":2}`（无 w/h） |
| GIF 头 | `w/h` 小端 |
| JPEG SOF 段 | `w/h` 大端，跳过 C4/C8/CC |

#### 2.2.11 `_edit_tokens` / `viewed_images`

| 用例 | 期望 | 说明 |
|---|---|---|
| before=1 条文本，after 追加一条带图 user 消息 | `[{"kb":0,"w":640,"h":480}]` | 标准"看图" |
| 图前加 `"[shot]"` 文本 | 同上 | 标签 ≤400 |
| after 只改文本 | None | 没有新增图 |
| before 已有同 payload 图，after 再加一张 | None（`added` 为空） | `had` 去重 |
| after 同时删旧图换新图 | 新图尺寸 | 旧图不在 had 则算新增 |
| 标签 401 字符 | None | `label > 400` |
| before 有未消耗 token | None | `i < len(a)` |

#### 2.2.12 `strip_image_parts` / `strip_reasoning_items`

| 用例 | 期望 |
|---|---|
| content `[image, text]` | 返回 1；image 变 `{"type":"input_text","text":"[harness] an attached image was removed because the API rejected it as invalid image data]"}` |
| content 非 list | 跳过，不计数 |
| 只认 `input_image` | `image`/`image_url` 不被替换 |
| reasoning + message | 返回 1，items 原地只剩 message |

#### 2.2.13 `retry_delay` / `connection_failure` / `network_error` / `refused_here`

| 用例 | 期望 | 断言 |
|---|---|---|
| `attempt=0..5` 的骨架 `0.2*2^min(a,32)` | 0.2,0.4,0.8,1.6,3.2,6.4 | **位相等** |
| 抖动系数 | ∈[0.9,1.1] | 区间断言 |
| `attempt=40` | 骨架 `858993459.2`（2^32*0.2） | 位相等；抖动区间 |
| `connection_failure(ConnectionRefusedError())` | True | bool |
| `connection_failure(TimeoutError())` | False | bool |
| `network_error(TimeoutError())` | True | bool |
| `refused_here(ConnectionRefusedError("connection refused"), "http://127.0.0.1:4000")` | True | bool |
| `refused_here(ConnectionRefusedError(), "https://api.openai.com")` | False | host 不是本机 |
| errno 61/111 文案 | True | 字符串匹配 |

#### 2.2.14 `write_json` / `sha` / `read_json` / `src_hash`

| 用例 | 期望 | 断言 |
|---|---|---|
| `write_json({"items":[{"a":1,"b":[1,2]}]})` | 字节见 §1.5 样例 | 逐字节 |
| 中文值 | `ensure_ascii=False`，UTF-8 直出 | 逐字节 |
| 临时文件 | `transcript.json.tmp` 存在后 rename | 目录状态 |
| 返回值 | 与写入字节相同 | 相等 |
| `read_json(缺失, default)` | default | 相等 |
| `read_json(坏 JSON)` | 抛异常（不吞） | `should_panic`/Err |
| `sha` | 小写 hex，64 字符 | 相等 |
| `src_hash` | 只对 `test_src/` 固定树比较 | 同平台相等 |

#### 2.2.15 `modelicons`（`norm` / `base` / `build` / `icon_for` / `_brand` / `svg`）

合成用例可直接移植 `tests/test_model_icons.py:37–57`（原版夹具 `CATALOG`/`ICONS` 在 `:12–29`）：

| 输入 | 期望 |
|---|---|
| `claude-opus-4-5` | `claude-color` |
| `claude-opus-9-1`（比目录新） | `claude-color` |
| `acme-dev-anthropic-claude-opus-4-5-20260101` | `claude-color` |
| `us.anthropic.claude-sonnet-4-5-20250929-v1:0` | `claude-color` |
| `gpt-5.2` / `gpt-6.1-codex` / `acme-gpt-6.1-sol` / `o3-mini` / `gpt-oss-120b` | `openai` |
| `llama-3.3-70b-versatile` | `meta-color`（宿主 groq，制造商 meta） |
| `grok-4` | `grok` |
| `qwen3-coder-plus` | `qwen-color` |
| `mistral-large-latest` | `mistral-color` |
| `openrouter/anthropic/claude-opus-4.5` | `claude-color` |
| `totally-unknown-model` / `""` | `""` |
| 空 catalog + ICONS | `claude-opus-4-5 → claude-color`；`mystery-7b → ""` |
| 有 catalog + 空 icons | `gpt-5 → ""` |

真实内置索引冒烟（实跑）：

| 名称 | 期望 |
|---|---|
| `claude-opus-5-5` | `claude-color` |
| `gpt-6-astra` / `gpt-6.2-sol` | `openai` |
| `deepseek-v4.1-flash` | `deepseek-color` |
| `kimi-k3.1-pro` | `kimi-color` |
| `qwen3.8-max` | `qwen-color` |
| `glm-5.3` | `zai` |
| `minimax-m3` | `minimax-color` |
| `grok-4.7` | `grok` |
| `gemini-2.5-pro` | `gemini-color` |
| `nobody-1` / `""` | `""` |
| `acme-dev-anthropic-claude-opus-5-5-20260101` | `claude-color` |

结构断言（`tests/test_model_icons.py:87–93` 的移植）：

- `set(icons) == set(svg)`；`icons` 与 `heads` 已排序；`version == "1.107.0"`、`catalog == "models.dev, 2026-11-30"`。
- 每个 SVG 以 `<svg` 开头，且不含 `<script`、`\son[a-z]+=`、`javascript:`、`<foreignObject`（大小写不敏感）。
- `svg("../auth")`、`svg("a"*70)` 均为 None（SLUG 校验，`modelicons.py:22`、`154`）。
- `svg("claude-color")` 是 1696 字节，以 `<svg height="1em" style="flex:none;line-` 开头。
- `icons_for(["claude-opus-5-5","nobody-1"])` → `{"claude-opus-5-5":"claude-color","nobody-1":""}`（保序）。

#### 2.2.16 `brand`（行常量与拼装）

| 用例 | 期望 | 断言 |
|---|---|---|
| `MARK` 6 行 / `ALONG` 6 行 | 逐字节相等（含 braille） | 字符串 |
| 每行长度 | `6,6,6,9,4,3`，`WIDTH=9` | 整数 |
| `mark(p)` 每行 | `Text` 的 plain 长度 9（补齐后） | 字符数 |
| `banner(..., drawn=false)` | 返回 `beside[1:]`，每行前缀 2 空格 | 逐行 plain |
| `banner(..., drawn=true)` | 有文本的行：`"  " + row + "   " + text`（2/3 空格） | plain 相等 |
| 颜色 | 依赖 palette，只做快照/区间 | 不做逐位 |

### 2.3 哪些能逐字节、哪些只能区间

**能逐字节（L1/L2 硬断言）**：

- `tool_specs` 的默认档 JSON 字符串（1675 字符，sha 固定）。
- `DEFAULT_CONFIG` 两档 JSON。
- `prompt.md` 原始字节与渲染结果。
- `truncate_middle`、`invalid_arguments`、`error_detail`、`_connection_problem`、`strip_*` 的文案。
- `write_json` 的落盘字节（indent=1 / ensure_ascii=False / 尾 `\n`）。
- `image_mime`、`image_part` 的 data URL。
- `modelicons.icon_for` 的 slug（字符串，确定性）。
- `brand.MARK/ALONG/NAME/SLOGAN`。

**能逐位（f64 断言）**：

- `PRICING` 全部 52×4(+long) 个值（用 bits 夹具）。
- `retry_delay` 的骨架 `0.2*2^min(a,32)`。
- `estimate_tokens` 的整数（用整数断言即可）。
- 若把 `account()` 纳入本层：`round(cost,6)` 的结果（建议 fixture 给 bits）。

**只能区间/结构**：

- `retry_delay` 的抖动（`uniform(0.9,1.1)`），断言 `0.9*base <= x <= 1.1*base`，且 `base` 位相等。
- `now()`、`time.time()` 相关（状态行 elapsed、`t0`）。
- `image_size` 对真实图片的 `w/h` 可精确断言；`kb` 依赖 base64 长度，可精确。
- `sha(src_hash)` 跨平台不可比（路径分隔符）；只在同平台快照。
- `modelicons.index()` 的加载耗时（1.42ms 实测，仅作参考，不进断言）。

**不可比（不测）**：

- `random` 的具体序列（必须注入 seed 或只测骨架）。
- `getpass.getuser()`（`Agent.__init__` 750–753）——平台相关，注入。
- `uuid4` 的 session_id——注入固定值。
- `os.killpg`/信号在 Windows 的行为（03 的 Windows 专项）。

### 2.4 执行与对账命令

```powershell
# 生成/校验夹具（Python 侧，已实测可 import）
$env:PYTHONPATH='E:\Agent\FreeHand\src'; python tools/gen_fixtures.py --check

# Rust 侧（Windows 先注入 MSVC 环境，见 01-alignment.md:135）
cargo test -p freehand-core
cargo test -p freehand-server --features model-icons
cargo test -p freehand-tui brand
```

Rust 的 tie 行为必须实测后再定实现，可用最小程序：

```rust
// 期望与 Python 的 format/round 一致；若不一致，改为显式十进制舍入
println!("{:.1} {:.1} {:.2} {:.2}", 0.25, 0.75, 0.125, 0.375);   // 期望 0.2 0.8 0.12 0.38
```

> 本机 `rustc 1.98.1` 存在但 `link.exe` 缺失（MSVC 未注入），因此本手册**没有**声称 Rust 侧舍入已验证；
> 这是写实现前必须补的第一条实验（01-alignment.md:135 的同一问题）。

---

## 3. 文档缺口补充：`model-icons.json` 与 `brand.py`

### 3.1 资源结构（实测）

文件：`src/freehand/model-icons.json`，**446,616 字节**，**单行 JSON + 尾随 `\n`**（末尾字节 `0x0A`），
UTF-8 无 BOM，键按字母序（生成时 `sort_keys=True`，`scripts/model-icons.py:58`）。

| 键 | 类型 | 规模 | 语义 |
|---|---|---|---|
| `catalog` | string | 22 字符 | `"models.dev, 2026-11-30"`，生成日期 |
| `version` | string | 7 字符 | `"1.107.0"`（LobeHub 图标集版本） |
| `icons` | array | 99 | 保留下来的 slug，已排序 |
| `heads` | array | 141 | family 首段（含 ≥3 个连续小写字母，`modelicons.py:69–72`） |
| `models` | object | 1252 | 规范化模型名 → maker（如 `gpt-5.2 → openai`） |
| `families` | object | 340 | family → maker（如 `claude-opus → anthropic`） |
| `family_of` | object | 1982 | 模型名 → family（如 `claude-opus-4-5 → claude-opus`） |
| `svg` | object | 99 | slug → SVG 文本；**328,557 字节（320.9 KB）** |

体积分布：`svg` 占 320.9 KB，索引本体（去掉 svg）113,389 字节；最大的两个 SVG 是
`dolphin` 101,605 字符、`aionlabs-color` 73,369 字符（单个图标上限 200KB，`scripts/model-icons.py:55`）。

SVG 形态：`<svg ... fill="currentColor" fill-rule="evenodd" height="1em" style="flex:none;line-height:1" viewBox="0 0 24 24" width="1em" ...>`；
单色图标用 `currentColor`，彩色图标自带 `fill`（如 `#3859FF`）。生成时做了 `re.sub(r">\s+<", "><", body.strip())`
压缩相邻标签空白（`scripts/model-icons.py:56`），因此**文件里的 SVG 与上游 CDN 字节不完全相同**。

许可证：`src/freehand/model-icons.LICENSE`（1812 字节，models.dev 与 LobeHub 的 MIT notices）；
它不在静态服务扩展名白名单（`.html .js .css .svg`）里，所以不会经 HTTP 暴露（03-interfaces-server.md:95）。

### 3.2 生成链路（只在开发时跑）

`scripts/model-icons.py`（63 行）：

1. 从 jsDelivr 解析 `@lobehub/icons-static-svg` 的版本（36）。
2. 列出 `icons/*.svg`，过滤 `SLUG` 与 `-(text|brand)`（38–40）。
3. 拉 `models.dev/api.json`（41），`build()` 出索引（42）。
4. 收集所有 `provider/model` 与 `model`、`SERVICE_WORDS`、`session.SERVICES` 的名字（43–46），逐名求 `icon_for`（47）。
5. `kept = 排序后的非空结果`；`index = {**full, icons: kept, catalog: ...}`（48–49）。
6. **断言**用 `kept` 复算的每个名字与全集结果一致（51）——防止"只保留被用到的图标"改变答案。
7. 逐个下载 SVG、断言 `<svg` 开头且 <200KB、压缩相邻标签（52–56）。
8. `json.dumps(..., separators=(",",":"), sort_keys=True) + "\n"` 写盘（57–58）。

Rust 侧**不需要**这个脚本；它只说明资源是"预生成、运行时零网络"（`modelicons.py:4–9` 的设计声明，
`tests/test_model_icons.py:62` 断言源码里没有 `urllib|http.client|socket|https?://`）。

### 3.3 加载时机

Python（`modelicons.py:75–84`）：

```
index():
    with _lock:
        if _index is None:
            try: _index = json.loads(BUNDLED.read_text("utf-8"))
            except (OSError, ValueError): _index = {}
        return _index
```

- **首次调用时懒加载**，进程内一份；每次调用都在 `threading.Lock` 内检查 `_index is None`（不是无锁双检）。
- 解析失败 → `{}`，`icon_for` 因 `icons` 为空直接返回 `""`（110–112），服务不崩。
- 调用方只有 server：`GET /api/model-icons/<slug>.svg` 每次请求调 `svg()`（`server.py:800–807`），
  `POST /api/model-icons` 每次请求调 `icons_for()`（`server.py:982–985`）。CLI/TUI/headless 不调用。
- 实测首次加载 1.42 ms（含 446KB 读取 + 解析），之后是 dict 查找。

Rust 建议：

```rust
static BUNDLED: &[u8] = include_bytes!("../data/model-icons.json");
static INDEX: OnceLock<ModelIcons> = OnceLock::new();
pub fn index() -> &'static ModelIcons {
    INDEX.get_or_init(|| serde_json::from_slice(BUNDLED).unwrap_or_default())
}
```

- `unwrap_or_default()` 对齐 Python 的"解析失败变空"语义（不 panic、服务继续、图标全空）。
- 若走压缩嵌入，`get_or_init` 里先解压再解析，失败同样回落 `Default`。
- **不要每次请求都解析**（原版是进程内缓存）；也不要放在请求处理里做 `fs::read`（原版不读盘）。

### 3.4 服务接口（对齐 `03-interfaces-server.md` G8/P1）

- `GET /api/model-icons/{slug}.svg`：slug 是 `parts[2][:-4]`（去掉 `.svg`，`server.py:801`）；`svg()` 返回 None → 404
  `"No such icon."`（802–803）；成功 → `200`、`image/svg+xml`、`Cache-Control: max-age=604800`、
  CSP `sandbox; default-src 'none'; style-src 'unsafe-inline'`（805–807）。
- `POST /api/model-icons`：body `{"models":[str,…]}`，取前 **1000** 个、每个 `str(n)[:200]`、丢弃空串（983–984）；
  返回 `{"icons": {name: slug}}`（985）。前端按批请求并缓存（`web/app.js:2474–2491`），`-color` 决定
  mono/彩色 class（`app.js:2498`）。
- 服务端不做结果缓存（每次重算 `icon_for`），因此 Rust 也不应加请求级缓存，除非先证明行为等价。

### 3.5 打包方式与体积取舍

**方案 A（推荐起步）：`include_bytes!` 原样嵌入。**

```rust
static BUNDLED: &[u8] = include_bytes!("../data/model-icons.json");   // 446,616 B
```

- 优点：零构建脚本、零解压失败路径、只读静态段、`OnceLock` 一次解析。
- 路径：`include_bytes!` 相对**当前源文件**解析；把 `model-icons.json` 复制（vendored）到 `freehand-server/data/`
  或仓库根的 `assets/`，**不要在构建时引用 `../FreeHand/src/...`**（那会让构建依赖外部 checkout）。
- 代价：二进制 +446KB（未压缩）。对 `freehand-server`/`freehand-desktop`（Tauri 包通常 5–15MB）占 3–8%；
  对 `freehand-cli`/`freehand-tui` 完全没必要——用 Cargo feature 只在 `server`/`desktop` 编译进去。

**方案 B：构建期压缩嵌入（体积敏感时）。**

| 编码 | 字节 | 相对原文件 |
|---|---|---|
| 原文件 | 446,616 | 100% |
| zlib/deflate -9 | 127,412 | 28.5% |
| gzip -9 | 127,424 | 28.5% |
| LZMA (alone, preset 9) | 109,391 | 24.5% |
| 仅 svg（紧凑重排） | 333,219 | — |
| 仅 svg gzip | 105,739 | — |
| 索引去 svg | 113,389 | — |

- 纯 Rust 解压选 `miniz_oxide`（deflate，无 C 依赖，符合 `00-overview.md:132` 的 rustls 取向）；
  zstd/brotli 需要额外 crate 与更大的代码体积。
- 首次访问解压 127KB→446KB 约 1ms，内存峰值 +446KB；之后驻留。
- **不要**把 SVG 拆成独立文件：原版是单 JSON（`modelicons.py:21` 的 `BUNDLED`），拆分会改变 LICENSE 归集、
  测试断言（`set(icons)==set(svg)`）与文件字节契约。

**解析内存**：`serde_json` 反序列化到 `String` 会复制一份（~446KB 堆）；可接受。若要零拷贝，用
`#[serde(borrow)] &'a str` + `include_bytes!` 的 `'static` 生命周期，但 struct 带生命周期会传染 API，收益不值。

**体积影响结论**：

- desktop/server：+446KB 可接受（占包体个位数百分比），优先方案 A。
- cli/tui：不需要该资源（TUI 的 logo 是 `brand.py` 的 braille 行，不是这些 SVG），用 feature 排除。
- 若最终包体目标 <5MB 且已有多个大资源，切方案 B（deflate + miniz_oxide），但保持"失败回落空索引"。

### 3.6 `brand.py`：与模型图标无关

`brand.py`（65 行）是**终端启动画面**：把 logo 的中心线画成 braille 点阵，再按 `meter.spectrum` 的 8 段光谱
逐格着色。它不读 `model-icons.json`，也不服务 HTTP。

- 行常量 `MARK`/`ALONG` 已列在 §1.3.9（14–30）。
- `mark(p)`(33–43)：`stops = meter.spectrum(p)`（`meter.py:177–179`，返回 `p["s1"]..p["s8"]`）；
  对每行 `zip(MARK, ALONG)`，空格不着色，`_SCALE.index(at)/(len-1)` 作 t 传给 `meter.ramp`(170–174)；
  行尾补 `" " * (WIDTH - len(cells))`。
- `slogan(p)`(46–48)：`Text(SLOGAN, style=Style(color=p["dim"], italic=True))`。
- `banner(p, version, lines, drawn=True)`(51–65)：`beside = [Text(), head, slogan, Text(), *lines]`；
  `drawn=False` 时去掉首空行、每行前缀 2 空格；`drawn=True` 时 `mark` 补齐到 `len(beside)`，
  有文本的行拼 `"  " + row + "   " + text`。
- Rust 落点：`freehand-tui/src/ui/brand.rs`（`03-interfaces-tui.md:18`）。颜色依赖 palette，验证只做
  "plain 文本逐行相等 + 颜色快照"，不做逐位。

---

## 4. 最容易写错的 5 点

### 4.1 把 `_per_million` 写成十进制字面量

**错法**：`Rates { input: 1e-7, ... }`（图省事）或把 `0.1/1e6` 预先算成 `1e-7`。

**后果**：29 个费率差 1 ulp（`0x…af49` vs `0x…af48`）。单个 token 的成本差在 1e-9 量级，但：
(1) 定价夹具的位相等断言直接失败，且失败信息只显示两个"看起来一样"的浮点；
(2) `long_above` 边界附近（如 `inp == 272000`）的整次请求费率可能翻转，成本报表与 Python 版不可比；
(3) 后续 `round(cost,6)` 的进位可能因此不同，状态行的 `$0.12` 会变。**必须逐条用 `x / 1e6`。**

### 4.2 `truncate_middle` 按字节切

**错法**：用 `text[..head]` / `text[len-tail..]` 或 `String::truncate`。

**后果**：中文/emoji 被切在 UTF-8 序列中间 → Rust 侧 panic（切片越界）或静默产生替换字符；即使不 panic，
`removed` 数值按字节算会比 Python 大 3 倍，模型看到 `…[18 chars truncated]…` 而原版是 `…[6 chars…]`。
`tool_output_max_chars=40000` 的截断点会整体偏移，长输出任务里模型看到的内容不同。
**必须 `chars()` 计数、按 char_indices 切。**

### 4.3 JSON 三档混用（分隔符 / `ensure_ascii` / 缩进）

**错法**：用一个 `serde_json::to_string` 打天下；或用 `to_string_pretty`（2 空格）代替 `indent=1`。

**后果**：
- 落盘档：`to_string_pretty` 是 2 空格缩进，`transcript.json` 字节变 → `sha` 变 → `meta.transcript_sha` 与原版
  永远不等 → `load_transcript_if_edited` 每次启动都误判"用户编辑过"，反复回退 last_good（02 文档 §2.4 的坑被放大）；
- 请求档：`serde_json` 默认不转义非 ASCII，`tool_specs` 里的 `–`/`→` 会以 UTF-8 直出，而 Python 默认
  `\u2013`/`\u2192`。语义等价但**请求体字节不同**，L3 的"逐字段/逐字节"对账失败；
- `text_size` 用 `ensure_ascii=False`，若错用默认档，中文 transcript 的估算长度会翻几倍（每个中文 6 字符 vs 1）。

**对策**：一开始就写三个函数（`py_json_dumps` / `py_json_dumps_indented` / `py_json_dumps_compact`），
调用点按用途选，禁止"统一优化"。

### 4.4 Python falsy 与 `isinstance` 的语义被 `Option` 替代

**错法**：`if let Some(x) = cfg.get("api_base")`（`Some("")` 也走）；`args.get("command").is_some()`；
`timeout_s` 用 `is_ascii_digit`；`long_above` 用 `Option::unwrap_or(272_000)`。

**后果**（逐条都有实测差异）：
- `api_base: ""` 在 Python 走默认值（`plan_signs` 691、`refused_here` 609），Rust 会拿空串去比较/解析 → 判定翻转；
- `{"command": 123}` 在 Python 报 missing（387–393），Rust 若只判存在就会把数字当命令传给 bash；
- `timeout_s: "٣"`（阿拉伯数字）Python 判合法（395），Rust 用 ASCII digit 会误拒，模型收到一个原版不会有的错误；
- `bool` 是 `int` 子类：`timeout_s: true` Python 合法，Rust 的 `as_i64` 会得 1 或失败，行为不同；
- `pr.get("long_above") or 272000`：配置 `long_above: 0` 在 Python 被当缺失，`Option` 会保留 0 → 分级边界变 0。

### 4.5 `icon_for` 的匹配窗口、`-color` 优先级与 `svg()` 白名单

**错法**：
- family 窗口写成"长度 ≤3 的任意后缀"（原版是 **j 从 `min(len,i+3)` 递减到 `i+1`，即长度 3 或 2，永不取 1**，
  `modelicons.py:123–124`）；
- `_brand` 先试 `<t>` 再试 `<t>-color`（原版先 `-color`，94–97）；
- `loose` 规则用于 family 首段（原版 `loose=False`，139）；
- `svg()` 不做 `SLUG` 校验，直接用用户输入查表/拼路径（154）。

**后果**：
- 图标错配：`qwen3-coder-plus` 可能命中 `qwen3` 而不是 `qwen-color`；`llama-3.3-70b-versatile` 会显示 groq 而不是
  meta（原版用 family 的 maker，`icon_for` 137–140 的注释专门解释这一点）；
- `-color` 优先级错会让所有彩色图标退化成单色，前端 `slug.endsWith("-color")` 的 mono 分支跟着错；
- `svg()` 无白名单时，`..%2Fauth` 这类请求在 Rust 侧可能变成路径穿越（原版因为只在内存 map 查表才安全，
  但白名单是第二道防线，测试 `test_model_icons.py:74` 明确断言 404）。

---

## 附录 A：已采集的期望值（可直接作为夹具种子）

### A.1 `PRICING` 中与"十进制字面量写法"不同的 29 处

格式：`模型.字段 = repr`。

```
gpt-6.2-astra.cached_input=4.0000000000000003e-07   gpt-6.2-sol.cached_input=1.0000000000000001e-07
gpt-6.1-sol.cached_input=1.0000000000000001e-07     gpt-6.1-terra.cached_input=5.0000000000000004e-08
gpt-6-sol.cached_input=2.0000000000000002e-07       gpt-6-luna.input=1.0000000000000001e-07
gpt-5.6-sol.cached_input=4.0000000000000003e-07     gpt-5.6-terra.cached_input=2.0000000000000002e-07
gpt-5.6-luna.input=2.0000000000000002e-07           claude-fable-5-2.cached_input=2.0000000000000002e-07
claude-opus-5-5.cached_input=2.0000000000000002e-07 claude-sonnet-5-5.cached_input=2.0000000000000002e-07
claude-sonnet-5.cached_input=2.0000000000000002e-07 claude-haiku-5-5.input=1.0000000000000001e-07
claude-haiku-4-5.cached_input=1.0000000000000001e-07 gemini-4-carbon.cached_input=1.0000000000000001e-07
gemini-4-argon.cached_input=1.0000000000000001e-07  gemini-2.5-flash-lite.input=1.0000000000000001e-07
gemini-2.5-flash-lite.cache_write=1.0000000000000001e-07 gemini-2.5-flash-lite.output=4.0000000000000003e-07
kimi-k3.1-pro.cached_input=2.0000000000000002e-07   kimi-k3.cached_input=2.0000000000000002e-07
kimi-k2.7-code.cached_input=1.0000000000000001e-07  kimi-k2.6.cached_input=1.0000000000000001e-07
qwen3.8-flash.cache_write=2.0000000000000002e-07    qwen3.8-flash.output=4.6999999999999995e-07
glm-5.cached_input=2.0000000000000002e-07           glm-5.output=3.2000000000000003e-06
mistral-large-4.output=2.1000000000000002e-06
```

`claude-haiku-5-5.long.cached_input = 5.0000000000000004e-08` 也在此列（long 子表内，未计入 29 的顶层统计，
实现时同样必须用除法）。

### A.2 `tool_specs` 的两段文案（`repr`，可直接复制）

`description`（注意 `2>&1 &` 后两个空格）：

```python
'Run a bash command (bash -lc) as {user} in the workdir from config.json. Returns combined stdout+stderr and the exit code; the process group is killed after timeout_s seconds (default from config.json). For a job that should keep running, start it detached and log to a file: nohup CMD > LOG 2>&1 &  then read LOG later.'
```

`parameters.properties.description.description`（970 字符）：

```python
"Required: a clear, concise description of what this command does, in active voice and in the person's language. Never use words like 'complex' or 'risk'; just describe what it does. Use plain words, not internal reasoning. Do not echo the command's text, flags or file paths: the person often reads this description without seeing the command. For simple commands (git, npm, standard CLI tools), keep it brief (about 5–10 English words, or similarly concise in the person's language): ls → 'List files in current directory'; git status → 'Show working tree status'; npm install → 'Install package dependencies'. For commands harder to parse at a glance (pipes, obscure flags, etc.), add enough context to clarify what they do: find . -name '*.tmp' -delete → 'Find and delete temporary files recursively'; git reset --hard origin/main → 'Discard all local changes and match remote main'; curl -s url | jq '.data[]' → 'Fetch JSON from URL and extract data array elements'."
```

Rust 建议：这段用 `concat!` 分段写，段边界与原版 f-string/字面量边界一致（`and the ` + `exit code`），
避免抄错中间空格。

### A.3 `prompt.md` 的字节锚点

- 1152 字节；SHA-256 `aea7a9a804c2c1fa32fc42b90b36dd4cc49cc320afddf1f8ea624766e010802c`。
- 无 BOM；结尾 `and where.\n`（单个换行）。
- 占位符：`{transcript_path}` 出现 2 次（第 5 行段首与段中）、`{image_part}` 1 次。
- 渲染顺序：先 `transcript_path` 再 `image_part`（914–915 的链式 replace；两个占位符互不包含，顺序对结果无影响，
  但**必须都替换**，否则模型看到字面量 `{image_part}`）。
- `Agent.load_prompt` 读的是**会话目录**的 `prompt.md`（906），不是包内模板；包内模板由 `session.create` 写入
  （`02-runtime-session-auth.md:452`、`session.py:27`）。Rust 需要两份来源，不能只内嵌一份。

### A.4 `DEFAULT_CONFIG` 的两套键序（不一样，别合并）

`DEFAULT_CONFIG` 顶层 34 键（33 个配置键 + `_doc`，`193–268`）；`_doc` 有 32 条，覆盖 33 个配置键中的 32 个（**唯一没有 `compaction`**），
且 `accounts` 在 `_doc` 末尾、在顶层却排在 `request_extra` 之后：

顶层（33）：

```
model, api_base, provider, api_key_env, auth, stream, prompt_cache_key, reasoning_effort, reasoning_summary,
progress_updates, max_output_tokens, parallel_tool_calls, keep_reasoning_items, compaction, workdir, bash_timeout_s,
tool_output_max_chars, image_max_bytes, status_line, max_turns, max_cost_usd, pricing_per_token, context_window,
shell_environment_policy, send_reasoning, request_extra, accounts, retry_budget_s, request_max_retries,
stream_max_retries, unbounded_connection_retries, stream_idle_timeout_ms, _doc
```

`_doc`（32）：

```
model, api_base, provider, api_key_env, auth, stream, prompt_cache_key, reasoning_effort, reasoning_summary,
service_tier, progress_updates, max_output_tokens, parallel_tool_calls, keep_reasoning_items, workdir, bash_timeout_s,
tool_output_max_chars, image_max_bytes, status_line, max_turns, max_cost_usd, pricing_per_token, context_window,
shell_environment_policy, send_reasoning, request_extra, retry_budget_s, request_max_retries, stream_max_retries,
unbounded_connection_retries, stream_idle_timeout_ms, accounts
```

**两处顺序差异都是真实的**：`compaction` 只在顶层，`accounts` 一个在中间、一个在末尾。若有任何测试按"顶层键序 =
`_doc` 键序 + compaction"建模，会立刻失败。

### A.5 `model-icons.json` 的键序（文件内，字母序）

```
catalog, families, family_of, heads, icons, models, svg, version
```

### A.6 行号索引（本文件引用）

| 符号 | 行号 |
|---|---|
| `VERSION`/`H`/`RUNTIME_DIR` | 72–74 |
| `RETRY_DELAY_S`/`CONNECTION_RETRY_DELAY_S`/`NETWORK_ERRORS` | 75–77 |
| `NON_RETRYABLE_CODES`/`USAGE_LIMIT_CODE` | 79–88 |
| `_per_million` | 90–91 |
| `LONG_CONTEXT_ABOVE`/`PRICING` | 99–159 |
| `cached_pricing` | 162–176 |
| `base_model` | 179–191 |
| `DEFAULT_CONFIG` | 193–267 |
| `tool_specs`/`_tool_specs`/`TOOLS` | 269–317 |
| `now`/`sha`/`read_json`/`write_json`/`src_hash` | 321–350 |
| `image_mime`/`image_part` | 353–376 |
| `REQUIRED_ARGS`/`NO_RESULT`/`UNPAIRED` | 379–384 |
| `invalid_arguments` | 387–397 |
| `IMAGE_TOKENS_EST`/`text_size`/`estimate_tokens` | 400–429 |
| `IMAGE_TYPES`/`TEXT_TYPES`/`VIEW_LABEL_CHARS` | 432–434 |
| `image_payload`/`image_size` | 437–466 |
| `_edit_tokens`/`viewed_images` | 469–515 |
| `strip_image_parts`/`strip_reasoning_items` | 518–542 |
| `dev_message`/`user_message`/`truncate_middle` | 545–560 |
| `ModelError`/`image_input_error`/`_connection_problem` | 563–597 |
| `LOCAL_REFUSED_TRIES`/`refused_here` | 600–610 |
| `error_detail`/`_innermost` | 613–654 |
| `retry_delay`/`connection_failure`/`network_error` | 657–669 |
| `Cancelled`/`SessionBusy`/`plan_signs` | 672–696 |
| `Agent.__init__` | 699–754 |
| `Agent.tools` 属性 | 756–758 |
| `load_prompt` | 905–917 |
| `switch_api` | 919–943 |
| `modelicons.BUNDLED`/`SLUG`/`DATED` | 21–23 |
| `modelicons.norm`/`base` | 29–39 |
| `modelicons.build` | 47–72 |
| `modelicons.index` | 75–84 |
| `modelicons._brand` | 87–101 |
| `modelicons.icon_for` | 104–145 |
| `modelicons.icons_for`/`svg` | 148–156 |
| `brand.MARK`/`ALONG`/`WIDTH`/`NAME`/`SLOGAN`/`_SCALE` | 14–30 |
| `brand.mark`/`slogan`/`banner` | 33–65 |
| `meter.ramp`/`spectrum` | 170–179 |
| `server.py` GET/POST 图标路由 | 800–807 / 982–985 |
| `web/app.js` 图标消费 | 2469–2502 |
| `scripts/model-icons.py` 生成 | 35–59 |
| `tests/test_model_icons.py` 用例 | 12–93 |
