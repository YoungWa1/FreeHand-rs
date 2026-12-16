# 实现手册：session / auth / compaction / inputs

面向实现者。**前置阅读**：[docs/02-runtime-session-auth.md](../docs/02-runtime-session-auth.md)（下称"规格"）、
[docs/01-alignment.md](../docs/01-alignment.md)（对账体系）、[docs/05-plan.md](../docs/05-plan.md)（M3/M4/M9 门槛）。

本文件**不重复**规格的字段表、流程表、伪代码。它只回答规格留下的两个缺口：

1. **怎么在 Rust 里原样表达**（类型怎么定、顺序怎么保、字符串怎么切、档位怎么分）；
2. **怎么证明是对齐的**（逐项测试表、夹具扩展、可复现的黄金样本）。

行号一律指 `E:\Agent\FreeHand\src\freehand` 下的原始文件。凡标「已实测」的结论，都是在本机
（Python 3.13.13 / Windows 11，`platform.release()` 返回 `10`）用 `python -B` 跑原版模块得到的输出，
不是推断；复现方式见附录 A。

> 文档内出现的 Rust 片段是**契约示意**，用于固定语义与顺序，不是交付代码。本目录不交付任何实现文件。

> **0.1.4 更正（2026-12-10，优先于下文）**
>
> 本文的前 13 步按 0.1.1 写成，0.1.4 另有第 14 步。0.1.4 还要：`USER_SETTINGS` 21 项、`PROVIDER_SETTINGS` 9 项（均含
> `service_tier`）；`model_defaults` 5 键（多 `service_tier`）；`DEFAULT_MODELS` 含 `copilot:"auto"`；
> 末尾 `fit_effort` 收敛；`context_window` 走 `modelmetadata.lookup`。`auth.py` 新增 Google ADC；
> `inputs.py` 新增 Windows 路径/`wslpath`。**下文与本节冲突处，以本节为准。**

---

## 0. 落点

### 0.1 crate 与文件划分

按 [05-plan.md:58](../docs/05-plan.md) 与 [05-plan.md:73](../docs/05-plan.md) 的既定划分：

| 源文件 | 目标 crate | 建议模块 |
|---|---|---|
| `runtime/auth.py` | `freehand-runtime` | `auth.rs`（Store / pkce / callback / token） |
| `runtime/compaction.py` | `freehand-runtime` | `compaction.rs`（纯函数） + 摘要请求留在 `agent.rs` |
| `session.py` | `freehand-session` | `home.rs` `settings.rs` `store.rs` `lifecycle.rs` `context.rs` `skills.rs` |
| `inputs.py` | `freehand-session` + `freehand-tui` | `images.rs`（纯逻辑） / tui 侧做补全与历史 |

`inputs.py` 的 `find_images` / `image_path` / `existing` / `run_shell` / `shown_so_far` / `stop_shell`
（inputs.py:162-180、218-226、33-44、229-250、253-257、260-270）与 UI 无关，**必须移植**；
`FileIndex` / `ProjectHistory` / `InputCompleter`（inputs.py:47-159）绑 `prompt_toolkit`，随 TUI 阶段自研，
语义清单见规格 §8.4。

### 0.2 依赖方向（必须先定，否则会绕死）

```
freehand-core        config(DEFAULT_CONFIG/_doc) / prompt.md / text / json_fmt / providers_meta / base_model
    ↑
freehand-providers   SSE、四类 provider（M2）
    ↑
freehand-runtime     agent loop / auth / compaction（M3）
    ↑
freehand-session     磁盘布局 / 设置合并 / context 块 / 附件输入（M4）
```

三条硬约束：

1. **`DEFAULT_CONFIG`、`base_model`、provider 元数据（`RESPONSES`/`ANTHROPIC`/`CHAT` 常量、
   `api_base`/`api_key_env`/`DEFAULT_MODELS`）必须落在 `freehand-core`**。`session.py:25` 直接
   `from freehand.runtime.agent import DEFAULT_CONFIG, base_model`，`session.py:24` 依赖
   `runtime.providers` 的三个常量；若 Rust 侧照抄这条导入链，`freehand-session` 就要依赖整个
   `freehand-providers`（HTTP/SSE/WebSocket）与 `freehand-runtime`（agent 主循环）。把这三样提到 core，
   依赖图才与 [05-plan.md:34](../docs/05-plan.md) 的 M1 清单一致。
2. `freehand-session → freehand-runtime` 只允许用 **`auth` 的凭证查询面**：`home()`（auth.py:56-57）、
   `Store::has_login()`（auth.py:153-155）、`providers.api_key(env)`（session.py:287）、`auth.get_json`
   （session.py:315、343）。用 module 可见性限制，不要 re-export 整个 runtime。
3. **MCP 段是注入点，不是依赖**。`context_block` 要 `mcp.servers(load_settings())` 与
   `mcp.note(names, own_command()+" mcp")`（session.py:896-899）。MCP 属 M8，若 session 直接依赖
   `freehand-workbench` 会形成 M4→M8 的环。定成 trait：

```rust
pub trait McpSection {
    /// settings["mcp_servers"] 中值为 object 且含 command 或 url 的项，按 dict 键序（mcp.py:57-60）
    fn server_names(&self, settings: &Value) -> Vec<String>;
    /// 逐字符拼出 <mcp_servers> 段（mcp.py:437-442）
    fn note(&self, names: &[String], command: &str) -> String;
}
```

### 0.3 三个"先决定，别边写边决定"的问题

| 问题 | 决策 | 依据 |
|---|---|---|
| JSON 写盘是否需要保序 | **全域 `serde_json` 开 `preserve_order`** | Python `dict` 保序，`serde_json` 默认按字母序（[01-alignment.md:16](../docs/01-alignment.md)）；`session.json`/`config.json`/`settings`/`models.json`/`transcript.json` 全部是"读→改→写回"，键序漂移即字节漂移 |
| 锁在 Windows 上要不要加 | 见 §2，**加**：Unix `flock` 与上游一致，Windows 无条件 `LockFileEx` 并显式标注为**新增语义**；不提供 `FREEHAND_LOCK` 运行期开关（2026-12-08 终态） | 上游 Windows 上 `fcntl = None`（session.py:19-22、auth.py:29-32），加了就是新语义（[README.md:71](../docs/README.md) 已承认这条是"新增语义，须显式标注"） |
| `session.py:506` 的空标题 | **0.1.4 已有 `if text else ""`，无需特殊处理** | 0.1.1 的 `IndexError` 在 0.1.4 已修复；旧附录 A.6 只适用于 0.1.1 |

---

## 1. 实现蓝图

### 1.1 会话存储的类型设计

#### 1.1.1 路径与 HOME

```rust
/// $FREEHAND_HOME：空字符串等同未设置（Python `or`，auth.py:57）
pub fn home() -> PathBuf {
    match std::env::var_os("FREEHAND_HOME") {
        Some(v) if !v.is_empty() => PathBuf::from(v),
        _ => dirs_home().join(".freehand"),   // Windows: %USERPROFILE%
    }
}
```

- `std::env::var("FREEHAND_HOME")` 遇非 UTF-8 会 `Err`，Python `os.environ.get` 返回 `str`（PEP 538 可能已转换）——
  用 `var_os` 并接受 `PathBuf` 更贴近"路径就是字节"的语义，也避免实现者误用 `var().unwrap()`。
- **不展开 `~`，不 canonicalize**（auth.py:57 只做拼接）。`sessions_dir()` = `home()/"sessions"`（session.py:114-115）。
- 目录创建权限：只有 auth 写入路径显式 `mode=0o700`（auth.py:123、184）；`_settings_lock` 用默认 mode（session.py:188）。
  建议统一 0700，但要在差异表里写"home 的 0700 在 Unix 上是加强"（规格 §1.1 已标注）。

#### 1.1.2 会话 ID：`SessionId` newtype，不做校验

```rust
/// 20261203-150000-abcdef（session.py:435），本地时区、无 %z
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct SessionId(String);
```

生成（session.py:435）：

```rust
fn new_session_id(now: DateTime<Local>, rand6: &str) -> SessionId {
    SessionId(format!("{}-{}", now.format("%Y%m%d-%H%M%S"), rand6))  // 6 位小写 hex（uuid4().hex[:6]）
}
```

要点：
- 只有**创建**时生成；读取时**不校验格式**（`find` 只做 `startswith`，session.py:689）。
- 同一秒内靠 6 位随机后缀区分；随机源必须可注入（对齐 [01-alignment.md:108](../docs/01-alignment.md) 的 UUID 注入要求）。
- 不要把 ID 解析成 `DateTime`：有测试会话、手改的 ID 都不能让 `sessions list` 失败。

#### 1.1.3 `SessionInfo`：已知字段强类型 + 未知键透传

这是最容易写错的地方：`session.json` 是**用户可编辑的 JSON**，而 `set_title`（session.py:775-779）是
"读整个文件 → 改一个键 → 写回整个文件"。Rust 若用 `#[derive(Deserialize)] struct SessionInfo` 只声明
已知字段，用户手加的键（配置、备注、上游将来新增的键）会在第一次改名时**被静默删除**。

```rust
pub struct SessionFile {
    /// 保留全部键的原样内容与插入序，可在其上改写
    raw: Map<String, Value>,
}

impl SessionFile {
    pub fn id(&self) -> Option<&str>;          // session.py:455
    pub fn cwd(&self) -> Option<&str>;         // session.py:455
    pub fn project(&self) -> Option<&str>;     // session.py:455-459；老会话无此键（project_path，464-466）
    pub fn created(&self) -> Option<&str>;     // "%Y-%m-%dT%H:%M:%S%z"（456）
    pub fn interactive(&self) -> Option<bool>;
    pub fn title(&self) -> Option<&str>;
    pub fn worktree(&self) -> Option<&Map<String, Value>>;  // {"branch","base"}，457-459
    pub fn set_title(&mut self, t: &str);      // 原位替换；键已存在则位置不变（619）
}
```

派生字段与落盘字段必须**分开**，因为 `info()` 往结果 dict 里塞了四个不落盘的键（session.py:478-490）：

| 键 | 类型 | 来源 | 是否写回 session.json |
|---|---|---|---|
| `turns` | int | `meta["turn"]`，缺省 0（478） | 否 |
| `updated` | float | meta.json 的 **mtime**；meta 空则 session.json 的 mtime（479） | 否 |
| `asked` | float | `messages.json` 最后一条的 `time`；否则 `updated`（481-487） | 否 |
| `has_messages` | bool | `bool(records)`（484） | 否 |
| `path` | Path | 目录（489） | 否 |
| `meta` | object | 整份 meta.json（490） | 否 |
| `title` | string | 文件里的 title **或** `first_user_text`（488） | 只有 `set_title` 会写 |

`info()` 的读取顺序不可换（session.py:469-491）：
1. 读 `session.json`，`FileNotFoundError`/`ValueError` → 返回 `{}`（**空 dict，不是报错**，472）；
2. 读 `.state/meta.json`，失败 → `{}`（475-477）；
3. 计算四个派生字段；
4. `data["asked"] = data["asked"] or data["updated"]`（487）——**这是 falsy 或**，`asked == 0.0` 时用 `updated`；
5. `title` 兜底 `first_user_text`；`path`、`meta`。

`updated` 的取法有个隐蔽分支：479 行用 `meta` 的**真值**决定读哪个文件的 mtime。`meta` 为空 dict 时读
`session.json` 的 mtime。Rust：

```rust
let updated = if !meta_obj.is_empty() {
    fs::metadata(d.join(".state/meta.json"))?.modified()    // 读失败会抛，Python 同
} else {
    fs::metadata(d.join("session.json"))?.modified()
};
```
转 `f64` 用 `SystemTime::duration_since(UNIX_EPOCH).as_secs_f64()`（Python `st_mtime` 是 float 秒）。

#### 1.1.4 `Settings`：`Value` + 保序，不要类型化成 struct

`config.json` 是"用户手写的设置"，`read_settings` 的**设计意图**就是"坏文件抛错、不假装是默认值、
不覆盖文件内容"（session.py:127-128）。因此：

```rust
pub struct Settings(pub Map<String, Value>);   // Map = serde_json::Map（preserve_order 下是 IndexMap）
```

必须保序的理由是**写回字节**：`save_setting` 是"读整份 → 改一个键 → 写回"（session.py:237-243），
若 Rust 用 `BTreeMap`，第一次改设置就会把用户的键按字母序重排，`config.json` 全文件字节改变。

`read_settings` 的错误分档（session.py:126-149）——**这是有意的四种不同文案**，逐字对照：

| 情形 | 结果 | 文案 |
|---|---|---|
| 文件不存在 | `Ok({})` | —（130-133） |
| 读失败/解码失败 | `Err(SettingsError)` | `"{path} cannot be read ({exc})."`（135） |
| JSON 非法 | `Err` | `"{path} is not valid JSON (line {lineno}, column {colno}: {msg}). Fix it, or move the file away to start from the defaults."`（139-140） |
| 非 object | `Err` | `"{path} must hold a JSON object ({{...}}), not {typename}. Fix it, or move the file away to start from the defaults."`（142-143） |
| `compaction` 校验失败 | `Err` | `"{path}: {exc}"`（148） |

实现要点：
- `line`/`column` 来自 Python `json.JSONDecodeError`，**serde_json 的行列号与 Python 不一定相同**
  （尤其列计数、tab 处理）。这是 L2 文案对账的必然失败点，必须用夹具覆盖（§4.2 T-M6）并接受"行列号可能不同"，
  在差异表登记；或自己写一个与 CPython 一致的位置计算（成本高，不建议）。
- `typename`：Python `type(data).__name__` → `list` / `str` / `int` / `float` / `bool` / `NoneType`。
  Rust 要映射（`Value::Array`→`"list"`、`String`→`"str"`、`Number`→`"int"`/`"float"`、`Bool`→`"bool"`、`Null`→`"NoneType"`）。
- `load_settings()`（152-158）吞掉 `SettingsError` 返回 `{}`；`cli.main` 用硬失败版本。**两条路径必须都存在**。

#### 1.1.5 `models.json`：一份缓存服务所有 provider

结构 `{"fetched": float, "catalog_synced": float, "models": {slug: {...}}}`（session.py:331、379-380）。
`models_cache()`（300-305）读不到或非 object → `{}`；**只吞 `FileNotFoundError`/`ValueError`**，
其它 OSError 会抛（Python 里 `read_text` 的 `PermissionError` 不被 `except (FileNotFoundError, ValueError)` 捕获，
会冒泡）。Rust `match` 要知道这一点：不是"一律 `unwrap_or({})`"。

`context_window()` 的回落链（session.py:388-392）**是三步 `or`**，且第 4 步与第 3 步重复（`bm` 已 lower，
规格 §1.6 也指出）：

```rust
fn context_window(model: &str) -> Option<i64> {
    let cached = models_cache().models.get(model);
    let bm = base_model(model);
    cached.and_then(|e| e.context_window)          // 注意：缓存里是 0 时，Python 的 or 会跳过
        .or_else(|| CONTEXT_WINDOWS.get(model).copied())
        .or_else(|| CONTEXT_WINDOWS.get(&bm).copied())
        .or_else(|| CONTEXT_WINDOWS.get(&bm.to_lowercase()).copied())
}
```
**坑**：Python 这里是 `x or y or z`，缓存里 `context_window: 0` 会被 `or` 跳过；`Option::or_else` 对
`Some(0)` 不会跳过。对齐写法要么把 0 归一成 `None`（`filter(|n| *n != 0)`），要么就承认差异并测。建议前者。

### 1.2 Python 真值语义：先写辅助函数，再写 14 步

14 步里出现 11 次 `or`、3 次 `dict.get(k, default)`、2 次 `if not x`。这三者语义**互不相同**，混用即错：

| Python 写法 | 语义 | Rust 必须 |
|---|---|---|
| `a or b` | 返回第一个**真值**，否则最后一个 | `first_truthy(vec![a, b])`，返回 `Value`，不是 `Option` |
| `d.get(k, default)` | 键**不存在**才用 default；值为 `None` 也是 `None` | `match d.get(k) { Some(v) => v, None => default }` |
| `if not v` | falsy 判定 | `!truthy(v)` |
| `{k: v for k, v in d.items() if ...}` | 按 **d 的插入序** | 遍历 `IndexMap` 迭代器，不要遍历白名单常量 |

```rust
/// Python 布尔真值。注意 `0.0`、`""`、`[]`、`{}`、`false`、`null` 全为假。
pub fn truthy(v: &Value) -> bool {
    match v {
        Value::Null => false,
        Value::Bool(b) => *b,
        Value::Number(n) => n.as_f64().map(|f| f != 0.0).unwrap_or(true),
        Value::String(s) => !s.is_empty(),
        Value::Array(a) => !a.is_empty(),
        Value::Object(o) => !o.is_empty(),
    }
}

/// Python `a or b or c ...`：返回第一个真值，全部为假时返回最后一个（空输入返回 Null）。
/// 取 owned 的 `Vec<Value>`，避免调用处出现"引用临时值"的写法。
pub fn first_truthy(vals: Vec<Value>) -> Value {
    let mut last = Value::Null;
    for v in vals {
        if truthy(&v) { return v; }
        last = v;
    }
    last
}

/// Python `str(x)`：`True`→"True"、`None`→"None"、`1.5`→"1.5"、`123`→"123"、字符串原样。
pub fn py_str(v: &Value) -> String { /* 按 §1.2 上表实现 */ }
```

`str(x or "")` 这类"先把假值换成空串再转字符串"的写法（session.py:426）也要一个
`py_str_or_empty(v: &Value) -> String`：`None`/`False`/`0`/`""`/`[]`/`{}` → `""`，其余用 Python 的 `str()`
表示（`true`→`"True"`、`1.5`→`"1.5"`、`123`→`"123"`）。这直接影响 `model` 的值，进而影响
`model_changes` 与 `context_window`（§1.3 第 11、13 步；第 14 步再做 effort 收敛）。

### 1.3 设置合并 14 步：Rust 表达与顺序理由

规格 §3.3 给了 14 步的自然语言。下面给**可直接照写**的执行顺序，每一步标出"为什么必须在这个位置"。
所有行号指 `session.py::new_config`（395-430）。

> 片段是**语义契约**：省略了错误传播（`?`）、借用与临时值处理。`first_truthy` 取 owned `Vec<Value>`、
> `py_str` 取 `&Value`，是为了让每处"Python `or` 链"的字面顺序一眼可对照。逐字实现时按此顺序写，
> 不要为了借用检查而重排候选顺序——**候选顺序就是优先级**。

前置：`new_config(cwd, interactive, overrides)` 的签名要让 `overrides: Option<&Map>`，
**不要**把它合并进 `settings`（两者优先级不同，且 `same` 的计算依赖原始 `settings`）。

```rust
pub fn new_config(cwd: &Path, interactive: bool, overrides: Option<&Map<String, Value>>)
    -> Map<String, Value>
{
    let settings = load_settings();                                   // (1) 397，吞错版

    // (1) 398-399：gw 只认 object 且 api_base 为真值（空串不算）
    let mut gw: Option<Map<String, Value>> = settings.get("gateway")
        .and_then(|v| v.as_object())
        .filter(|g| g.get("api_base").is_some_and(truthy))
        .cloned();

    // (2) 400-401：显式 provider 覆盖禁用网关
    if overrides.and_then(|o| o.get("provider")).is_some_and(truthy) { gw = None; }

    // (3) 402-405：路由；model 的候选顺序是 overrides.model → settings.model → DEFAULT_MODEL
    let route: Option<Map<String, Value>> = gw.as_ref().map(|g| {
        let model = py_str(&first_truthy(vec![
            overrides.and_then(|o| o.get("model")).cloned().unwrap_or(Value::Null),
            settings.get("model").cloned().unwrap_or(Value::Null),
            Value::String(DEFAULT_MODEL.into()),
        ]));
        let mut r = Map::new();
        r.insert("model".into(), Value::String(model.clone()));       // model 先插入
        r.extend(gateway_route(&model, g));                            // 再展开路由键
        r
    });

    // (4) 406-408：name 的候选顺序 route.provider → overrides.provider → settings.provider → RESPONSES
    let name = py_str(&first_truthy(vec![
        route.as_ref().and_then(|r| r.get("provider")).cloned().unwrap_or(Value::Null),
        overrides.and_then(|o| o.get("provider")).cloned().unwrap_or(Value::Null),
        settings.get("provider").cloned().unwrap_or(Value::Null),
        Value::String(providers::RESPONSES.into()),
    ]));
    let prov = providers::get(&name);

    // (5) 409-414：初始 config 的键序就是 final config.json 的骨架
    let mut config = Map::new();
    config.insert("provider".into(), name.clone().into());
    config.insert("model".into(), DEFAULT_MODELS.get(&name).cloned().unwrap_or(Value::Null)); // CHAT → null
    config.insert("reasoning_effort".into(), DEFAULT_CONFIG["reasoning_effort"].clone());
    config.insert("workdir".into(), cwd.display().to_string().into());
    config.insert("auth".into(), "auto".into());
    config.insert("api_key_env".into(), prov.api_key_env.into());
    config.insert("retry_budget_s".into(), Value::Null);
    if !prov.api_base.is_empty() { config.insert("api_base".into(), prov.api_base.into()); }  // 413-414，条件插入！

    // (6) 415：连接是否与 settings 一致
    let same = route.is_some() || py_str(&first_truthy(vec![
        settings.get("provider").cloned().unwrap_or(Value::Null),
        Value::String(providers::RESPONSES.into()),
    ])) == name;

    // (7) 416：设置层。遍历 settings 的插入序，不是遍历 USER_SETTINGS 的顺序
    for (k, v) in settings.iter() {
        if USER_SETTINGS.contains(&k.as_str()) && (same || !PROVIDER_SETTINGS.contains(&k.as_str())) {
            config.insert(k.clone(), v.clone());     // 已存在 → 原位替换（IndexMap 语义 == Python dict.update）
        }
    }

    // (8) 417：路由覆盖设置层
    if let Some(r) = &route { for (k, v) in r { config.insert(k.clone(), v.clone()); } }

    // (9) 418-421：交互会话
    if interactive {
        config.insert("max_turns".into(), Value::Null);
        config.insert("reasoning_summary".into(), "auto".into());
        config.entry("progress_updates".into()).or_insert(Value::Bool(true));   // setdefault，尊重设置层
    }

    // (10) 422-425：网关、连接 ID、model_defaults 快照
    config.insert("gateway".into(), gw.map(Value::Object).unwrap_or(Value::Null));
    config.insert("connection_id".into(),
        settings.get("active_connection").filter(|v| truthy(v)).cloned()
            .unwrap_or_else(|| "current".into()));
    let mut defaults = Map::new();
    for k in ["reasoning_effort", "context_window", "max_output_tokens", "request_extra", "service_tier"] {
        // Python: (overrides or {}).get(k, config.get(k)) —— 键不存在才回落，值为 None 不回落
        let v = match overrides.and_then(|o| o.get(k)) {
            Some(v) => v.clone(),
            None => config.get(k).cloned().unwrap_or(Value::Null),
        };
        defaults.insert(k.into(), v);
    }
    config.insert("model_defaults".into(), Value::Object(defaults));

    // (10b) 0.1.4：effort 收敛在最后一步（见 (14)）

    // (11) 426-427
    let model = py_str_or_empty(&first_truthy(vec![
        overrides.and_then(|o| o.get("model")).cloned().unwrap_or(Value::Null),
        config.get("model").cloned().unwrap_or(Value::Null),
        Value::String(String::new()),
    ]));
    for (k, v) in model_changes(&config, &model) { config.insert(k, v); }

    // (12) 428：overrides 最高
    if let Some(o) = overrides { for (k, v) in o { config.insert(k.clone(), v.clone()); } }

    // (13) 429：context_window 兜底，注意读的是 config["model"]（已是 overrides 覆盖后的值）
    config.entry("context_window".into()).or_insert_with(|| {
        match config.get("model") {
            Some(m) if truthy(m) => context_window(&py_str(m)).map(Value::from).unwrap_or(Value::Null),
            _ => Value::Null,
        }
    });
    // (14) 0.1.4：config["reasoning_effort"] = fit_effort(config.get("reasoning_effort"), model_efforts(config))
    config
}
```

**顺序不可交换的六处（每条都会改变 config.json 字节或取值）：**

1. 第 5 步的 `api_base` 是**条件插入**（413-414）。`DEFAULT_MODELS[CHAT]` 是 `None`（session.py:29），
   CHAT provider 的 `api_base` 是空串（providers.py:761），所以 CHAT 会话的 config 里**没有** `api_base` 键。
   已实测：`new_config` 基线键序为
   `provider, model, reasoning_effort, workdir, auth, api_key_env, retry_budget_s, api_base, gateway, connection_id, model_defaults, context_window`（附录 A.2）。
2. 第 7 步必须遍历 `settings` 的插入序。已实测：settings 里的 `model_options`、`compaction`、`progress_updates`
   按其在文件中的相对顺序追加在 `api_base` 之后（附录 A.2 场景 B）。
3. 第 8 步覆盖第 7 步。路由里的 `provider`/`api_base` 会压掉设置层的同名键，但**位置不变**。
4. 第 9 步的 `setdefault(progress_updates, True)`（421）必须用 `entry().or_insert()`：
   settings 里写了 `progress_updates: false` 时**不能**被改成 true。已实测场景 B：`progress_updates = False`。
5. 第 10 步的 `model_defaults` 必须在第 12 步**之前**快照。它记的是"连接默认值"，用途是换模型时知道
   原来是什么（`model_changes`）。若放到第 12 步之后，overrides 会被记进 default，换模型的语义就变了。
6. 第 11 步传的是**局部 `model`**，但第 13 步读的是 **`config["model"]`**。两者在第 12 步之前可能不同：
   `overrides.model` 要到第 12 步才写进 config。已实测场景 C 印证了路由 model 与 config.model 的先后。

**`gateway_route` 的键序也是契约**（session.py:169-181）：

| 分支 | 判定（子串，不是前缀） | 返回键序 |
|---|---|---|
| Claude | `"claude-" in model`（176） | `provider, api_key_env, auth, accounts, api_base`（`{"provider":..., **route, "api_base":...}`，177-178） |
| Gemini | `"gemini-" in model`（179） | `provider, api_base, api_key_env, auth, accounts`（180） |
| 其它 | — | 同上（181） |

`base = str(gw["api_base"]).rstrip("/")`；Claude 分支再剥尾部 `/v1`（178，`base[:-3]`）。
实测：`api_base="http://127.0.0.1:4000/v1"` + `model="vendor/claude-opus-5-5"` → `api_base="http://127.0.0.1:4000"`（附录 A.2 场景 C）。

**`model_changes` 的两条分支语义不同**（session.py:222-234）：

```rust
fn model_changes(config: &Map<String, Value>, model: &str) -> Map<String, Value> {
    let options = config.get("model_options").filter(|v| truthy(v));       // 224，falsy 或
    let mut out = Map::new();
    if options.is_none() {                                                  // 225-227：只返回一个键
        let window = config.get("model_defaults").and_then(|d| d.get("context_window"));
        out.insert("context_window".into(),
            first_truthy(vec![window.cloned().unwrap_or(Value::Null), ctx_or_null(model)]));
        return out;
    }
    let options = options.unwrap().as_object().unwrap_or(&Map::new());
    let defaults = config.get("model_defaults").and_then(|d| d.as_object());
    // 228-230：三项用 defaults.get(k)（键不存在 → Null，不是回落 DEFAULT_CONFIG）
    for k in ["context_window", "max_output_tokens", "request_extra"] {
        out.insert(k.into(), defaults.and_then(|d| d.get(k)).cloned().unwrap_or(Value::Null));
    }
    // 230：reasoning_effort 有默认值
    out.insert("reasoning_effort".into(),
        defaults.and_then(|d| d.get("reasoning_effort")).cloned()
            .unwrap_or(DEFAULT_CONFIG["reasoning_effort"].clone()));
    // 231：只跳过 None —— false / "" / 0 都要保留（与 226 行的 or 语义相反！）
    if let Some(per) = options.get(model).and_then(|v| v.as_object()) {
        for (k, v) in per { if !v.is_null() { out.insert(k.clone(), v.clone()); } }
    }
    // 232-233：falsy 兜底
    if out.get("context_window").map_or(true, |v| !truthy(v)) {
        out.insert("context_window".into(), ctx_or_null(model));
    }
    out
}
```

> 已实测坑：场景 B 里 `model_options` 的键是 `gpt-6.1-sol`，而会话 model 是 `gpt-6.2-sol`（来自 settings.model），
> 所以 per-model 选项**不生效**，`context_window` 最终取 `1050000`（来自 `CONTEXT_WINDOWS`），不是 111。
> per-model 匹配是**精确字符串相等**，不是前缀。

### 1.4 `<context>` 块：拼装顺序与 40000 码点截断

#### 1.4.1 parts 顺序（session.py:878-900）

| # | part | 出现条件 | 源码 |
|---|---|---|---|
| 1 | `<environment>…</environment>` | 总是 | 883 |
| 2 | `<user_instructions path="…">…</user_instructions>` | `$FREEHAND_HOME/AGENTS.md` 存在且是文件 | 884-890 |
| 3..n | `<project_instructions path="…">…</project_instructions>` | `project=True` 且 `project_files(cwd)` 非空；**从 git 根到 cwd，每目录一个** | 885-890 |
| n+1 | `<skills>…</skills>` | `skills(cwd, project)` 非空 | 891-895 |
| n+2 | `<mcp_servers>…</mcp_servers>` | `mcp.servers(settings)` 非空 | 896-899 |

拼接（900）：

```rust
format!("<context>\n{}\n</context>\n\n", parts.join("\n"))
```

- 第一个 part 后无空行；part 之间恰好一个 `\n`（`join` 产生，规格 §4.2）。
- 结尾固定 `\n</context>\n\n`——**两个**换行。这是"首条消息前缀"的结束标记，也是
  `first_user_text` 用 `rsplit("</context>")` 切分的位置（session.py:650）。
- 可选段不存在就完全不出现（`parts` 里不 push），不是留空标签。

`project=False` 只跳过 **project_instructions 与 skill_dirs 的项目部分**；用户级 AGENTS.md **仍然注入**（885-886）。
注意规格 §4.4 说得对，但有一个容易误读的点：skills 的项目目录由 `skill_dirs(cwd, project)` 控制（852-859），
所以 `project=False` 时 `<skills>` 段仍在，只是只剩 `$FREEHAND_HOME/skills`。已实测：非仓库目录
`project=True` 与 `project=False` 的输出**完全相同**（1057 字符，因为没有项目文件、也没有项目技能目录），
这会让"只测非仓库目录"的测试**测不出 project 开关**（§4.2 T-C5 专门补此例）。

#### 1.4.2 截断：40000 是**码点**，且顺序不可换

源码（session.py:887-890）：

```python
text = f.read_text(encoding="utf-8", errors="replace")
if len(text) > max_chars:                      # len() 是码点数
    text = text[:max_chars] + f"\n…[truncated; full file: {f}]"
parts.append(f'<{tag} path="{f}">\n{text.strip()}\n</{tag}>')
```

正确 Rust：

```rust
let text = decode_lossy(&fs::read(&f)?);                 // errors="replace"
let text = if text.chars().count() > max_chars {
    let head: String = text.chars().take(max_chars).collect();   // 按码点切，不是 &text[..max_chars]
    format!("{head}\n…[truncated; full file: {}]", f.display())
} else { text };
parts.push(format!("<{tag} path=\"{}\">\n{}\n</{tag}>", f.display(), py_strip(&text)));
```

四条必须做到：

1. **判定用码点数** `chars().count()`，不是 `len()`（字节）。规格 §4.4 已强调，但真正的危险在**上一跳**：
   若实现者图省事写成 `text.len() > 40000 && text.is_char_boundary(40000)`，中文 AGENTS.md 会被提前截断。
2. **切点用 `chars().take(n)`**，不要 `String::truncate`（在 UTF-8 中间会 panic）。也不要
   `text.char_indices().nth(n)` 后 unwrap（越界即 panic）。
3. **先截断，再拼标记，最后整体 `strip()`**。顺序换了会改变尾随空白与标记的相对位置。
   已实测两个边界（附录 A.3）：
   - `"a"×40001` → 该段 40086 字符（40000 + 86 字符标记），尾部是 `…/AGENTS.md]`，**无尾随换行**；
   - `"中"×20001`（60003 字节，20001 码点）→ **不截断**，段长 20003 字符 / 60005 字节。
     这条用例是"按字节切"实现的照妖镜：按字节实现的长度会是 40000 左右且出现乱码。
4. `{f}` 是 `Path` 的**原样** `str()`（589 行 `str(f)`），不做 shell 转义、不转反斜杠。Windows 上就是
   `C:\Users\…\AGENTS.md`（实测）。

**`errors="replace"` 的差异（规格未覆盖，必须实测备案）**：Python 的 UTF-8 decoder 对每个非法字节产出一个
`U+FFFD`；Rust `String::from_utf8_lossy` 对每个 **maximal subpart** 产出一个 `U+FFFD`。对
`b"\xE0\x80"`，Python 给 2 个，Rust 给 1 个。后果是 token 估算与字节都不同。建议：
- 默认用 `from_utf8_lossy`（与绝大多数真实文件一致），
- **加一条夹具**：往 AGENTS.md 写 `\xE0\x80\xFF`，把 Python 输出 dump 成期望，若 Rust 不匹配则自己实现
  "逐字节替换"策略。这是 [01-alignment.md:164](../docs/01-alignment.md) 允许的"期望值只能由 Python 侧产生"。

#### 1.4.3 其余必须照搬的纯逻辑

| 函数 | 行号 | 实现要点（易错处） |
|---|---|---|
| `environment` | 812-821 | `os` 行：Darwin 用 `mac_ver()[0]`，其它 `platform.system() + " " + platform.release()`；Windows 11 上 `release()` 返回 `"10"`（实测 `Windows 10 (AMD64)`）。`shell` = `$SHELL` 的 basename，未设置用 `sh`（Windows 恒为 `sh`）。`date` 是**本地**日期。`git repository` 行只在 `git_root` 成功时追加，且 git 输出正斜杠 |
| `git_root` | 767-773 | 命令固定 `git -c core.fsmonitor=false rev-parse --show-toplevel`（764，安全措施，注释 762-763）；`timeout=5`；rc≠0 或 stdout 空 → `None`；结果 `stdout.strip()` |
| `project_files` | 798-809 | `cwd.resolve()` → `root = git_root(cwd) or cwd` → 收集 `cwd` 与满足 `root == p \|\| root in p.parents` 的父目录 → `reversed`（root 先，cwd 后）→ 每目录 `AGENTS.md` 优先于 `CLAUDE.md`（`break`）。**非仓库时只有 cwd 一层**（已实测：`project_files` 返回 `[]`，因为 tmp 下没放文件；仓库用例见附录 A.4） |
| `skill_dirs` | 852-859 | `[$HOME/skills]`，project 时再加 `git_root(cwd) or cwd` 与 `cwd` 各自的 `.agents/skills`、`.freehand/skills`，`dict.fromkeys` 去重保序（已实测 5 条，附录 A.4） |
| `skills` | 862-875 | `sorted(root.glob("*/SKILL.md"))`——**按路径字符串排序**。Windows 分隔符是 `\`，排序键随之变化；Rust 要按 `OsStr`/`Path` 的字节序比较（不要先转成 `/`）。同名**后者覆盖前者**但保留首次插入位置（`IndexMap`） |
| `front_matter` | 830-849 | 首行 `strip()=="---"`；到下一个 `---`；`key: value` 用**第一个**冒号切分；值是 `>`/`\|`/`>-`/`\|-` 时置空串并把后续缩进行用**单空格**拼接；否则 `strip("\"'")`。无冒号/空 key/`#` 开头跳过 |
| `description` | 873 | `" ".join(desc.split())[:500]` → `split_whitespace().join(" ")` 再按**码点**取 500 |
| `own_command` | 903-912 | `which("freehand")` 的 `resolve().parent == current_exe().parent` → `"freehand"`；否则 `shlex.quote(exe) + " -m freehand"`。Windows 上 `which` 要处理 `PATHEXT`；`shlex.quote` 的规则是"无特殊字符原样，否则单引号包裹 + 内部 `'` → `'\''`"，**注意它不认识 Windows 路径语法**，所以 `C:\…\python.exe` 会被单引号包起来（实测输出 `'C:\…\python.exe' -m freehand mcp`）——这是原行为，照抄 |
| `GIT` 常量 | 764 | 被 `inputs.FileIndex._scan` 复用（inputs.py:68），要 `pub` |
| `clip_title` | 510-518 | 80 **码点**；`cut = line[:79]`；`cut.rfind(" ")` 且 `space > 40` 时在空格处断；`rstrip(" ,;:-")`；末尾 `…`。中文无空格 → 硬切。已实测：`"a"*90` → 80 码点且以 `…` 结尾；`"a"*39+" "+"b"*60` → 在空格处断成 75 码点。**禁止用字节下标** |
| `first_user_text` | 494-507 | 找第一条 `role=="user"`；`content` 可能是裸字符串（Chat）或 parts 列表（其它 API，504）；`text.rsplit("</context>", 1)[-1].strip()` 后取**首个非空行**再 `clip_title`；空串返回 `""`（0.1.4 已有保护） |
| `all_sessions` / `for_cwd` | 521-529、751-758 | 过滤条件 `turns or has_messages`；排序键 `asked` 降序；`for_cwd` 额外要求 `cwd == str(cwd)` 与 `interactive or !interactive_only` |
| `find` | 532-535 | `startswith(prefix)` 且**恰好 1 个**才返回；0 个或歧义都返回 `None` |
| `trash` | 593-612 | 见 §2.5 |
| `set_title` | 615-619 | 读改写整份 `session.json`，`indent=1`（**ASCII 转义档**） |
| `clean_title` | 670-675 | 两次循环剥 `#`、`*_`\`"'“”‘’「」『』`、再剥 `^(title\|标题)\s*[:：]\s*`；末尾 `rstrip(".。!！")` 后取 80 码点 |
| `project_path` | 464-466 | `info.get("project", info.get("cwd"))`——注意是 `get` 的**键不存在**语义：键存在且为 `None`（无项目会话）时返回 `None`，**不回落 cwd** |

**`project_path` 的这条细节非常容易写错**：`info.get("project", info.get("cwd"))` 在
`"project": null`（`cwd=None` 创建的会话，session.py:455-456）时返回 `None`，而不是 `cwd`。
Rust 若写成 `project.or(cwd)` 就会把无项目会话误判成有项目，进而在 `fork` 时传错 `project`（553-554）。

### 1.5 三套 JSON 编码档 × 三套写盘策略（不可统一）

#### 1.5.1 编码档

| 档 | 规则 | 写入方 |
|---|---|---|
| **A. ASCII 转义** | `json.dumps(data, indent=1)`，`ensure_ascii` 默认 True；尾随 `\n` | `session.json`（session.py:460、619）、`session.create` 写的 `config.json`（454）、`models.json`（332、379-380）、`auth.json`（auth.py:134）、`fork` 里的 `.state/meta.json`（581 用 `json.dumps(meta, indent=1)`）、`auto_title` 的临时 config（652，`json.dumps(cfg)` **无 indent**） |
| **B. UTF-8 原样** | `ensure_ascii=False`；尾随 `\n` | `transcript.json`、`meta.json`、`journal.jsonl`（agent.py:336-341、880-883）、`messages.json`（session.py:578）、`_atomic_write_json` 写的 `config.json`/`models.json` 的**改写版**（session.py:199-203） |
| **C. 紧凑（无 indent）** | `json.dumps(cfg)` 默认分隔符 `", "` / `": "` | `auto_title` 临时 agent 的 config（session.py:652）、`transcript.json` 归档 `compaction-…json` 实际走 `write_json`（B 档） |

**这里有两条规格未点明的交叉：**

1. `config.json` **同时属于 A 档和 B 档**：
   - `session.create` 首次写（session.py:454）→ **A 档**（ASCII 转义）；
   - `save_setting`/`write_settings` 改写（199-203）→ **B 档**（`ensure_ascii=False`）。
   也就是说：一个会话的 `config.json` 首次写入时中文被转义，一旦用户改了全局设置而它被某条路径改写，
   就变成原样 UTF-8。**这不是笔误，是实现必须复刻的分裂**。测试要分别覆盖两种进入方式。
   （`models.json` 同理：332 走 `_atomic_write_json` = B 档；379-380 也走 B 档；但规格 §1.6 里
   `models.json(? 见 1.6)` 的疑问应以此结论收口——`models.json` 从未以 A 档写过。）
2. `fork` 写的 `.state/meta.json`（session.py:695）是 **A 档**，而 `Agent.save_meta`（agent.py:1059-1061）是 **B 档**。
   fork 之后第一次 `save_meta` 会把中文从 `\uXXXX` 变回原样——同样是原行为。

**A 档在 Rust 里没有现成开关**。`serde_json` 没有 `ensure_ascii` 选项，必须自己做 escape。
CPython 的规则（已实测，附录 A.5）：

| 输入 | A 档输出 | B 档输出 |
|---|---|---|
| `😀` (U+1F600) | `"\ud83d\ude00"`（**UTF-16 代理对，小写 hex**） | `"😀"` |
| `U+2028` / `U+2029` | `"\u2028"` / `"\u2029"` | 原样 |
| `U+00A0` | `"\u00a0"` | 原样 |
| `U+007F`（DEL） | `"\u007f"` | 原样 |
| `U+0001` | `"\u0001"` | `"\u0001"`（控制字符**两档都转义**） |
| `\t \n \r \b \f` | 短转义 | 短转义 |
| `"` `\` | `\"` `\\` | 同 |
| `/` | `/`（不转义） | `/` |

实现建议（两条都可行，选一条并写死）：

- **推荐**：用 `serde_json::ser::PrettyFormatter::with_indent(b" ")` + 自定义 `Formatter::write_string_fragment`
  之外的 escape，即包一层 `Serializer`，对 `> 0x7F` 的字符输出 `\uXXXX`，增补平面用
  `c.encode_utf16(&mut buf)` 输出两个 `\uXXXX`。
- 备选：先按 B 档序列化，再对输出字符串做**字符串内**的非 ASCII 替换。可行前提是"JSON 文本里非 ASCII
  只可能出现在字符串字面量内"——这对合法 JSON 成立，但需要正确的状态机（不能简单全局替换，否则会把
  已有 `\u` 的 `u` 后内容误判）。备选方案更脆，只在前者工期不允许时用。

`indent=1` 的空容器：Python 输出 `[]` / `{}`（不换行），serde 同（规格 §1.3 已说）。嵌套缩进已验证：
`{"c":[1,{"d":null}]}` → 元素 2 空格、内层键 3 空格、`]` 回 1 空格（附录 A.5）。

#### 1.5.2 写盘策略

| # | 策略 | tmp 名 | 原子性 | fsync | 权限 | 用在哪 |
|---|---|---|---|---|---|---|
| **W1** | 直接 `write_text` | 无 | 否 | 否 | umask | `session.create` 的 `prompt.md`/`config.json`/`session.json`（445、454、460）、`set_title`（619）、`fork` 的 `messages.json`/`meta.json`（578、581） |
| **W2** | 固定名 tmp + `os.replace` | `{name}.json.tmp`（`path.suffix + ".tmp"`） | 是 | 否 | umask | `agent.write_json`（agent.py:884-889）→ `transcript.json`、`meta.json`、`journal` 之外的 JSON、compaction 归档 |
| **W3a** | pid+随机 tmp + `os.replace` | `.{name}.{pid}.{hex6}.tmp` | 是 | 否 | umask | `session._atomic_write_json`（199-203）→ `config.json`、`models.json` |
| **W3b** | pid tmp + `os.replace` + `chmod` | `.{name}.{pid}.tmp` | 是 | **是** | 0600 + `chmod` 双保险 | `auth.Store._write_private`（auth.py:122-131）→ `auth.json`、`host_id` |

为什么不能统一：

1. **W2 的固定 tmp 名是并发缺陷**。两个进程同时写 `transcript.json` 会撞同一个 `transcript.json.tmp`
   （规格 §1.2 已指出）。统一成 W3a 会更安全，但那是行为改变——必须在 CHANGELOG 登记，
   且**不能顺手改**，因为 `sync()` 的 sha 比对（agent.py:1042-1057）与压缩前的 sha 复核
   （agent.py:1451-1455）都是围绕这个无序世界设计的。
2. **W1 的"非原子"是可观测行为**：`session.json`/`config.json` 写入中途被打断会留下**半截文件**，
   而 `info()` 对非法 JSON 返回 `{}`（469-473）→ 会话从列表消失。若 Rust 统一改成原子写，
   这个"消失"路径就测不到了，且磁盘上不会再出现半截 `session.json`。这属于行为改变。
3. **W3b 的 `chmod` 是双保险**（auth.py:131）：`os.replace` 已保留 inode 权限，但作者仍然再 chmod 一次。
   Rust 要对齐就要在 rename 后 `set_permissions(0o600)`，即使 `OpenOptions::mode(0o600)` 已设。
4. **W3b 有 fsync，W3a 没有**（199-203 无 fsync；auth.py:129 有 `os.fsync`）。不能"顺手都给 fsync"：
   会改变崩溃恢复的文件形态与性能特征。

Rust 侧对应写法：

```rust
// W2
let tmp = path.with_file_name(format!("{}.tmp", path.file_name()...));   // transcript.json.tmp
fs::write(&tmp, raw)?; fs::rename(&tmp, path)?;                          // Unix; Windows 见下

// W3a
let tmp = path.with_file_name(format!(".{}.{}.{}.tmp", name, pid, hex6));
fs::write(&tmp, raw)?; fs::rename(&tmp, path)?;

// W3b
let f = OpenOptions::new().write(true).create(true).truncate(true).mode(0o600).open(&tmp)?;
write_all; f.sync_all()?;                                   // fsync
fs::rename(&tmp, path)?;                                    // 目标已存在时 Unix 原子覆盖
fs::set_permissions(path, Permissions::from_mode(0o600))?;   // 双保险
```

**Windows 的 `rename` 不是 `os.replace`**：
- `std::fs::rename` 在 Windows 上**可以覆盖已存在的文件**（走 `MoveFileExW(MOVEFILE_REPLACE_EXISTING)`），
  但有前提：目标未被以不兼容的共享模式打开。已实测：目标被 `open()` 持有时 `os.replace` 抛
  `PermissionError [WinError 5]`（§2.6），`fs::rename` 行为相同。
- 目录的 rename 到另一目录内**可以**成功（已实测 `os.replace(dir, trash/sess)` → OK），
  所以 `trash()` 用 `fs::rename` 是可行的，只要跨盘不涉及（跨盘 `MoveFileExW` 失败，`shutil.move` 会退化为
  copy+delete——**`shutil.move` 有跨盘回调，`fs::rename` 没有**，这是 §2.5 的分支）。

### 1.6 `first_user_text` 的空串保护（0.1.4）

0.1.4 的 `session.py:494-507`：

```python
text = text.rsplit("</context>", 1)[-1].strip()
return clip_title(text.splitlines()[0]) if text else ""
```

`if text` 已经守住空串，**不存在 IndexError**。0.1.1 的旧调研（附录 A.6）看到的是没有这层保护的版本；
不要据此实现“返回 Err”或“panic”，也不要再把它登记为差异。

仍要保留的边界：`records[-1]` 的 `time` 可能是 `NaN`；排序用 `total_cmp`，不要 `partial_cmp().unwrap()`。

### 1.7 `inputs.py` 的移植边界

必须照抄的纯逻辑（已核对源码行号）：

| 函数 | 行号 | 要点 |
|---|---|---|
| `IMAGE_RE` | 29-30 | 三个捕获组；组 3 的字符类**额外允许** `\u00a0`/`\u202f` 与 `\\.`；后缀用**前瞻** `(?=$|[\s,.;:)!?])` 不消费。Rust `regex` crate **不支持 backreference 但支持 lookahead？** —— 不支持。`regex` 无 lookaround，必须改用 `fancy-regex`，或手工改写为"匹配后检查下一个字符"。这是可量化的移植风险：整段正则要重写并逐例对账（≥12 个用例，含 macOS 窄空格文件名） |
| `existing` | 33-44 | `expanduser()`（Rust 无内置，需自己实现 `~` 展开：仅当首段是 `~` 或 `~/`）；不绝对则 `cwd / path`；失败则对 `(" ","\u202f")` 与 `("\u202f"," ")` 各试一次**AM/PM 前**的空白互换（`re.sub(a + r"(?=[AP]M\.\w+$)", b, ...)`）。这里也有 lookahead，同样要换 `fancy-regex` 或手写 |
| `find_images` | 162-180 | `raw = g1 or g2 or re.sub(r"\\(.)", r"\1", g3)`——**只有裸路径还原反斜杠转义**；去重按 `Path` 相等；`read_bytes()` **无 try**（读失败冒泡，规格 §8.1 建议复刻）；`len(data) <= max_bytes` 才尝试 `image_part`；问题文案 `"{path} was not attached (too large)"` / `"(not a valid image)"` |
| `image_path` | 218-226 | 整段文本即路径时：`strip()` 后首尾同引号（`'"`）剥引号；还原 `\\.`；含 `\n` 或后缀不匹配 → `None` |
| `image_mime` / `image_part` | agent.py:353-367、370-376 | **只看魔数**：PNG 8 字节、JPEG 3 字节、GIF87a/89a、`RIFF`+`WEBP`(8..12)；`detail: "auto"`；base64 **标准字母表带 padding** |
| `run_shell` | 229-250 | `bash -lc`；`start_new_session`（进程组）；`stdin=DEVNULL`；stdout 合并 stderr；`read1(65536)`；`truncate_middle(..., max_chars, None)`。Windows 无 bash → `OSError`（原行为，M9 另行决定） |
| `stop_shell` | 260-270 | `killpg(SIGTERM)` → 等 2s → `killpg(SIGKILL)` → `wait()`；Windows 需 Job Object（[05-plan.md:159](../docs/05-plan.md)） |
| `shown_so_far` | 253-257 | 最后 200 个 chunk 拼接 → 按字节取末 200_000 → `\r\n`→`\n` → **每行的最后一段 `\r` 之后的内容**（进度条重绘语义） |

`FileIndex.matches` 的排序（inputs.py:83-101）是"元组排序"：`(rank, len(path), path)` 升序取 30。
注意第 3 个键是**小写路径字符串**，Rust 里要对 `String` 排序（不是 `PathBuf`），否则 Windows 分隔符不影响
但大小写归一必须一致。`MAX_FILES = 20000`（22），`15` 秒缓存（58），`GENERATED` 正则（24-25）。

---

## 2. 并发与锁

### 2.1 上游现状（已实测 `fcntl` 在 Windows 上 ImportError）

| 锁 | 文件 | 原语 | 阻塞 | Windows 实际行为 | 源码 |
|---|---|---|---|---|---|
| 设置读改写 | `<home>/config.lock` | `flock(LOCK_EX)` | 等 | **不加锁**（`if fcntl:` 为假） | session.py:184-196 |
| 凭据刷新 | `<home>/auth.lock` | `flock(LOCK_EX)` | 等 | **不加锁** | auth.py:181-192 |
| 单会话运行 | `<session>/.state/session.lock` | `flock(LOCK_EX\|LOCK_NB)` | 立刻 `SessionBusy` | **不加锁**，直接 yield | agent.py:1558-1572 |
| 删除前检查 | 同上 | `LOCK_EX\|LOCK_NB` → 立即 `UN` | `RuntimeError` | **裸 `import fcntl` → ImportError 崩溃** | session.py:596-606 |

要点：
- 锁文件都以 `"a+"`/`"a"` 打开（session.py:189、auth.py:185、agent.py:1557）。flock 只认 inode，
  与打开模式无关，但**必须用追加/创建模式**，否则锁文件不存在时行为分叉。
- 互斥的真实边界不是锁，而是 **sha 比对**：`sync()`（agent.py:1042-1057）比 `meta["transcript_sha"]`；
  压缩写回前重读并比 sha，不一致就放弃（agent.py:1451-1455）。**这套"无序世界"的设计本身就是契约**：
  它默认允许多进程并发写，靠 sha 检测冲突。Windows 上补锁 = 把"可能冲突"变成"排队"，语义变了。
- `settings` 的读改写全程持锁，但 `read_settings()` 单独调用**不持锁**（session.py:126-149）。

### 2.2 终态（2026-12-08 裁决）：不做运行期开关

需求方与实现方已裁决：**不实现 `FREEHAND_LOCK` 运行期开关**。最终语义：

- **Unix**：用 `flock` 与 Python 一致（阻塞/非阻塞/解锁见 §2.3），与上游逐位对齐。
- **Windows**：**无条件加锁**，用 `LockFileEx` 锁整文件（`(0, 0xFFFFFFFF, 0xFFFFFFFF)`，见 §2.4）。这是一处
  **新增语义**——上游在 Windows 上因为 `if fcntl:` 为假而**完全不加锁**（§2.1）。必须在代码注释、`--help`/
  CHANGELOG 与验收判据（`docs/11 A-M9-04`）里显式标注"Windows 默认加锁是增强，不是对齐"；台账见 `docs/07` 第
  41/182 条。
- 实现证据：`crates/freehand-session/src/lock.rs:1-11` 的模块注释写明"Windows uses `LockFileEx` over the whole
  file: Python on Windows takes no lock at all, so this is an *added* semantics"；全仓库检索 `FREEHAND_LOCK` =
  **0 命中**。

历史方案（**作废**，保留说明）：曾建议 `LockMode { Upstream, Strict }` + `FREEHAND_LOCK` 环境变量，让两端默认都
"对齐"上游、`strict` 作为显式增强。放弃原因：① 需求方要求 Windows 原生可用，而不加锁在并发写 `config.json`/
transcript 时会真实丢数据，风险大于"逐位对齐"的收益；② 运行期开关本身又是一个未验证分支，验收无法覆盖组合。
两套语义的差异（供理解增强的代价）：

| 场景 | 上游（Windows 无锁） | 本实现（Windows `LockFileEx`） |
|---|---|---|
| 两个 Freehand 同时改 `config.json` | 后写的赢，可能丢一次更新 | 串行，无丢失 |
| 两个进程同时起一个会话 | 都能跑，transcript 互相覆盖，靠 sha 事后察觉 | 第二个拿 `SessionBusy`（文案见 `agent.py:1568`） |
| `sessions rm`/`trash` 一个正在跑的会话 | **Windows 上直接搬走（上游是崩，见 §2.5）** | 拒绝，文案 `the model is working in that session in another Freehand; stop it there first`（`session.py:604-605`） |
| 与 Python 版混跑 | Windows 上 Python 不加锁 | **`LockFileEx` 对 Python 无效**，只防 Rust 版之间 |

最后一行很关键：**Windows 上 Python 与 Rust 混跑时，任何锁方案都无法让 Python 侧参与互斥**。
不要指望 `LockFileEx` 能防住 Python 版；它只防 Rust 版之间。

### 2.3 Unix：与 Python 互通

```rust
// 打开方式与 Python 一致：create + append（不 truncate，不写内容）
let f = OpenOptions::new().read(true).append(true).create(true).open(&lock_path)?;
// 阻塞互斥
nix::fcntl::flock(f.as_raw_fd(), FlockArg::LockExclusive)?;
// 非阻塞
match nix::fcntl::flock(fd, FlockArg::LockExclusiveNonblock) {
    Err(nix::errno::Errno::EWOULDBLOCK) => return Err(SessionBusy),   // 对应 BlockingIOError
    other => other?,
}
// 解锁（Python 用 LOCK_UN；析构时关闭 fd 也会释放，但要与 Python 对齐就显式 UN）
nix::fcntl::flock(fd, FlockArg::Unlock)?;
```

- 必须用 `flock(2)`，**不是** `fcntl(F_SETLK)`——后者与 `flock` 不互通，Python 用的是 `flock`。
- `BlockingIOError` ↔ `EWOULDBLOCK`/`EAGAIN`（Linux 上同值）。
- 不要在锁内做耗时 IO（Python 在 `_settings_lock` 里做了网络请求 `refresh_models`，见 session.py:315-333，
  即在锁外取数、锁内合并——照抄这个结构）。

### 2.4 Windows：`LockFileEx`（无条件，新增语义）

```rust
// LockFileEx 锁整个文件（全 0 区域），独占 + 非阻塞用 LOCKFILE_FAIL_IMMEDIATELY
let mut overlapped = OVERLAPPED::default();
LockFileEx(handle, LOCKFILE_EXCLUSIVE_LOCK | LOCKFILE_FAIL_IMMEDIATELY, 0,
           u32::MAX, u32::MAX, &mut overlapped)?;
// 失败且 GetLastError() == ERROR_LOCK_VIOLATION (33) → SessionBusy
```

- 锁区域取 `(0, 0xFFFFFFFF, 0xFFFFFFFF)`，即"整个文件"。用固定区域而不是"文件长度-1"，避免空文件锁不到。
- `UnlockFileEx` 用**完全相同**的 `OVERLAPPED` 偏移/长度，否则解锁失败。
- Windows 的锁是**强制锁**（mandatory），Unix 的 `flock` 是**建议锁**（advisory）。这意味着本实现中
  Windows 上"未加锁的读者"也会被挡，Unix 上不会。这是第二处语义差异，必须登记。
- `CreateFileW` 的共享模式要允许 read/write（`FILE_SHARE_READ | FILE_SHARE_WRITE`），只靠 `LockFileEx`
  做互斥；用独占共享模式会让"打开锁文件"本身失败，与 `"a+"` 的语义不符。

### 2.5 `trash()`：Windows 上的崩溃点与两套处理

上游（session.py:593-612）：函数体里 `import fcntl`（596）在 Windows 直接 `ImportError`——
即**Web UI 的"删除会话"在 Windows 上必然崩**。这不是"锁没生效"，是模块导入失败。

| 模式 | 行为 | 说明 |
|---|---|---|
| **终态（本实现）** | 先 `LOCK_EX\|LOCK_NB` 探测，成功后 `UN`，再搬 | Unix 与上游逐位一致；**Windows 上探测走 `LockFileEx`**（终态无条件加锁），失败抛 `RuntimeError`（604-605 文案）。上游 Windows 是 ImportError 崩溃，这里不崩——差异登记 |

搬移细节（599-612）：
1. `target = home/"trash"/d.name`；`target.parent.mkdir(parents=True, exist_ok=True)`；
2. `target` 已存在 → `{name}-{int(time.time())}`（610，秒级整数，可能再次冲突，**不重试**）；
3. `shutil.move`（611）——**不是 `os.rename`**：跨盘时 copy+delete。Rust 用 `fs::rename` 要先判断
   `EXDEV` 并回退到递归 copy+remove；Windows 上是 `ERROR_NOT_SAME_DEVICE`。
4. 什么都不删（注释 594-595：可原路移回）。

### 2.6 已实测的 Windows 文件语义（写盘策略的硬约束）

| 实测 | 结果 | 影响 |
|---|---|---|
| `os.replace` 覆盖一个**被 `open()` 持有**的文件 | `PermissionError [WinError 5]` | 任何 W2/W3 写盘在"另一个进程正读该文件"时都会失败；上游也是这个行为，**不要加重试**（规格 §3.5 已警告） |
| `os.replace(dir, other_dir/sess)` | 成功 | `trash()` 可用 rename 实现 |
| `import fcntl` | `ImportError` | 模块级 `fcntl = None`（session.py:19-22、auth.py:29-32） |

---

## 3. OAuth 登录（PKCE + 127.0.0.1 回调）

上游流程全文见规格 §6.4-§6.6。这里只补"写 Rust 时会卡住的地方"。**该流程已在 Windows 上用假授权服务器
端到端跑通**（附录 A.7），验证方案的可行性不是推测。

### 3.1 组件拆分

```
AuthStore      auth.json 的 load/save/host_id/_locked   （auth.py:106-192）
Pkce           32 随机字节 → b64url
CallbackServer TcpListener + 最小 HTTP 服务           （auth.py:247-304）
TokenClient    post_form / get_json                    （auth.py:89-102）
login()        编排 + 校验                             （auth.py:325-387）
refresh()      access_token / _apply_token_response    （auth.py:194-243）
```

`SummaryRequest` 那种"代理对象"技巧（compaction.py:32-51）在 Rust 不需要；但 auth 不需要代理，
需要的是**把 HTTP 客户端、时钟、随机源、浏览器打开动作全部注入**（否则 §4.2 的 T-A 系列测不了）：

```rust
pub struct Deps<'a> {
    pub http: &'a dyn HttpClient,                 // post_form / get_json / HTTPError 体
    pub clock: &'a dyn Clock,                     // now() / sleep()，用于 300s 边界与 logout 退避
    pub rng: &'a dyn Rng,                         // verifier / state / nonce / host_id
    pub open_browser: &'a dyn Fn(&str),           // 默认 webbrowser.open
    pub notify: &'a dyn Fn(&str),
}
```

### 3.2 回调服务器（最容易写崩的地方）

Python 用 `ThreadingHTTPServer` + `BaseHTTPRequestHandler`（auth.py:247-304）。Rust 侧建议
**手写最小 HTTP/1.x**（约 120 行），不要引 axum/hyper（只为收一个 GET 引入整棵异步栈，
且要在 `login()` 的同步上下文里跑）。

必须复刻的行为契约：

1. **只接受 `GET`，路径必须 `== "/auth/callback"`**（271）。query 不参与路径比较。
   其它路径 → `404` + body `Not found.`（272）。
2. **accept 循环，直到收到合法回调或超时**。Python 的 `serve_forever` 会持续处理连接；
   浏览器在加载页面前常会请求 `/favicon.ico`。Rust 若"accept 一次就关服务器"，favicon 请求会抢在
   callback 前把服务器关掉，表现为"登录卡死到 600s 超时"。这是实现里最容易漏的一条。
3. **先校验 `state`**（275），再处理 `error`（278）、`code`（280）。顺序错会改变 400 文案。
4. query 解析：`{k: v[0]}`（274）——每键取第一个值；`parse_qs` 默认 `keep_blank_values=False`，
   空值被丢弃。Rust 用 `form_urlencoded::parse` 会保留空值，需要在解析后 `filter(|(_, v)| !v.is_empty())`，
   否则 `?code=&state=x` 的 `code` 会变成 `Some("")`（虽然后续 `if !code` 判断结果一致，但
   `q.get("state")` 的比较路径会不同）。
5. 响应体逐字（260-267）：

```text
<!doctype html><meta charset=utf-8><title>Freehand</title><body style='font-family:system-ui;padding:3em'><p>{text}</p></body>
```

   头：`Content-Type: text/html; charset=utf-8`、`Content-Length: {字节数}`。四种文案：
   - 200 `Signed in. You can close this window and return to the terminal.`
   - 400 `This sign-in link does not match the pending Freehand sign-in.`
   - 400 `ChatGPT was not connected. You can close this window.`
   - 400 `The callback did not contain an authorization code.`
   - 404 `Not found.`
6. 缺 `code` 时**还要把 `q` 改写成 `{"error": "missing_code"}`**（282），因为 `login()` 会读
   `result["error"]` 拼错误文案（357-358）。
7. **不打印访问日志**（`log_message` 被置空，257-258）。
8. `redirect_uri` 永远 `http://127.0.0.1:{port}/auth/callback`，**never `localhost`**（300 注释）。

### 3.3 PKCE 与授权 URL

- `verifier = b64url(32 随机字节)`（333）——**没有长度限制、没有 `A-Za-z0-9-._~` 约束检查**；
  `b64url` 是 urlsafe + 去 padding（64-65）。
- `challenge = b64url(sha256(verifier.as_bytes()))`，`method="S256"`（339）。
- `state`、`nonce` 各是 `secrets.token_urlsafe(32)`（334）→ 32 随机字节的 base64url（**去 padding**，
  长度 43）。注意 `token_urlsafe` 与 `b64url(32 bytes)` 输出相同，可直接复用。
- 参数顺序（337-346）决定 URL 里 query 的顺序，夹具比对时会看：
  `client_id, response_type, redirect_uri, scope, resource, state, nonce, code_challenge,
  code_challenge_method, ext_agent_host_id`，然后**条件**追加 `agent_name_hint`（仅首次）或
  `login_hint`（仅 reauth 且有 email）。
  已实测（附录 A.7）：`urlencode` 用 `quote_plus`，`scope` 里的空格变 `+`，
  `redirect_uri`/`resource` 的 `://` 变 `%3A%2F%2F`，`urn:uuid:x` 变 `urn%3Auuid%3Ax`。
  Rust `url::form_urlencoded::Serializer` 行为一致（空格 → `+`）。
- **先起监听再开浏览器**（335-351）：`cb = _Callback(...)` 在 `open_browser(url)` 之前。
  反了会丢回调（浏览器可能比服务器快）。

### 3.4 端口占用回退

```python
try:    ThreadingHTTPServer(("127.0.0.1", port), Handler)
except OSError:
    if port == 0: raise
    ThreadingHTTPServer(("127.0.0.1", 0), Handler)   # only the port may vary
```
（auth.py:288-293）

- 默认 `DEFAULT_PORT = 1455`（40）。
- 回退后**必须用实际端口**重建 `redirect_uri`（`self.port`，295），否则授权 URL 与监听端口不一致。
- 绑定地址恒 `127.0.0.1`，不是 `0.0.0.0`、不是 `::1`、不是 `localhost`（后者可能解析到 `::1`，导致
  IPv4 监听收不到回调——这是 300 行注释的原意）。
- 端口 0 时不再回退（0 本身就让系统分配）。
- Rust 注意：`TcpListener::bind` 默认**不设** `SO_REUSEADDR`；Python 的 `HTTPServer.allow_reuse_address=1`
  在 Unix 上允许 TIME_WAIT 复用。差异：连续两次登录后立刻重试，Rust 可能 `EADDRINUSE` → 走端口 0 回退 →
  **`redirect_uri` 端口变了，浏览器里旧的授权页失效**。可接受，但要测。

### 3.5 三次校验的次序（错一步就报错码不同）

回调后（auth.py:357-387）：

1. `result["error"]` → `AuthError("ChatGPT sign-in was not completed ({error})")`（357-358）。
2. `issued = result.get("client_id")`（359）——**client_id 从回调 query 里取**，这是 issued ID 的下发方式。
3. reauth：`issued` 存在且 ≠ 期望 → `AuthError("the callback returned a different client ID than this
   registration; not saved")`；否则 `issued = client_id`（360-363）。
4. 首次：`issued` 缺失或 == `DYNAMIC_CLIENT_ID` → `AuthError("registration incomplete: the callback did not
   contain an issued client ID")`（364-365）。
5. code exchange（367-372）：失败文案
   `code exchange failed (HTTP {code}, {err or 'no error code'}); run \`freehand login\` again`。
6. 无 `id_token` → `AuthError("token response did not contain an ID token")`（373-374）。
7. `check_id_token`（307-322），**不校验签名**（docstring 309 给了理由：刚从 TLS 端点拿到，OIDC Core 3.1.3.7）。
   校验顺序：`iss` 全等 `auth_base()` → `aud`（字符串或数组）含 client_id → `exp < now-60` 才算过期
   （**允许 60s 时钟偏移**）→ `nonce` → `sub` 非空。文案逐字见规格 §6.4。
8. reauth 且 subject 变了 → `AuthError("signed in as a different account; use \`freehand login --new-account\`
   to add it")`（376-377）。
9. 写回：`acct.update(subject, email, issuer, client_id=issued, ext_agent_host_id=host_id)` →
   `_apply_token_response` → `accounts[sub] = acct` → `active = sub` → `save` → 返回 `(acct, first)`（378-387）。

`jwt_claims`（68-73）：`token.split(".")[1]`，**补 `=` 到 4 的倍数**（`"=" * (-len(payload) % 4)`），
`urlsafe_b64decode`，`json.loads`；任何异常 → `AuthError("malformed ID token ({exc})")`（含 Python 异常文本，
Rust 无法逐字复刻，登记差异）。Rust 用 `base64::engine::general_purpose::URL_SAFE_NO_PAD` 前要先补 padding，
或使用 `URL_SAFE` 的宽松解码。

### 3.6 token 刷新：300s 余量与双检

```rust
const REFRESH_MARGIN_S: f64 = 300.0;               // auth.py:42

pub fn access_token(&self, force_refresh: bool) -> Result<String> {
    let acct = self.active()?;                                      // 196
    if acct.refresh_token.is_none() {
        return Err(NeedLogin("not signed in with ChatGPT; run `freehand login`"));   // 198
    }
    // 快路径：严格大于（199）
    if !force_refresh && expires_at(&acct) - REFRESH_MARGIN_S > now() {
        return Ok(acct.access_token.clone());
    }
    let seen = acct.access_token.clone();                           // 201
    let _guard = self.locked()?;                                    // 202
    let data = self.load()?;                                        // 203 重新 load
    let acct = active_account(&data)?;                              // 204-206
    let fresh = expires_at(&acct) - REFRESH_MARGIN_S > now();        // 207
    // 208-209：双检
    if fresh && (!force_refresh || acct.access_token != seen) {
        return Ok(acct.access_token.clone());
    }
    /* POST ... grant_type=refresh_token, client_id, refresh_token, resource（不带 scope，213 注释） */
}
```

双检的真值表（这是"最容易写成两种错误之一"的地方）：

| `fresh` | `force_refresh` | token 是否被别人换过 | 行为 |
|---|---|---|---|
| true | false | — | 直接返回（不算双检，快路径已覆盖） |
| true | true | 换过（≠ seen） | **直接返回别人的**，不刷新 |
| true | true | 没换（== seen） | 继续刷新（强制刷新未生效） |
| false | false | — | 刷新 |
| false | true | — | 刷新 |

已实测（附录 A.7）：
- `expires_at - 300 == now` → **恰好走刷新**（严格 `>`），1 次请求，refresh_token 轮换；
- `force_refresh=true` 且 `expires_at` 已 fresh、`access_token` 被别人改成 `AT-OTHER` → **0 次请求**，返回 `AT-OTHER`。

错误分支（210-225）：

| 情形 | 处理 |
|---|---|
| `HTTPError`，`error_code(body)` ∈ `TERMINAL_REFRESH_ERRORS`（44-45） | `_clear_tokens` → `save` → `NeedLogin("the ChatGPT sign-in is no longer valid ({code}); run \`freehand login\`")` |
| `HTTPError` 其它 | `AuthError("token refresh failed (HTTP {status}, {code or 'no error code'})")` |
| `URLError`/`TimeoutError`/`ConnectionError`/`ValueError` | `AuthError("token refresh failed ({Class})")`，`{Class}` 是**类名**（如 `URLError`、`TimeoutError`、`JSONDecodeError`）——Rust 要映射自己的错误枚举到这些名字，否则文案对不上 |

`_apply_token_response`（233-243）：
- `access_token`、`refresh_token`、`expires_in` 三者缺失（**falsy 判定**，`0` 也算缺失）→
  `AuthError("token response is missing {field}")`。
- `scopes = str(token.scope or "").split() or acct.scopes or []`——注意是"新 scope 为空则保留旧 scope"。
- 一次性 update 六字段 + `saved_at`（UTC `%Y-%m-%dT%H:%M:%SZ`）；`id_token` 有才写。
- `expires_at = time.time() + float(expires_in)`——**本地时钟**，不是绝对时间戳。
- `plan_usage = PLAN_SCOPE in scopes`（241）；`has_login` 要求它（153-155）。已实测：`_clear_tokens` 后
  `plan_usage` 仍在，但 `has_login` 为假（因为 `refresh_token` 没了）。

`_clear_tokens`（228-230）**只删 4 个键**：`access_token`、`refresh_token`、`id_token`、`expires_at`。
已实测保留：`client_id`、`subject`、`email`、`ext_agent_host_id`、`issuer`、`plan_usage`、`saved_at`、
`scopes`、`token_type`。这是"登出后还能用同一 issued client_id 重登"的关键。

### 3.7 `error_code` 的 falsy 语义

```python
err = data.get("error")
if isinstance(err, dict): return err.get("code") or err.get("type")
return err if isinstance(err, str) else data.get("code")
```
（auth.py:76-86）

已实测（附录 A.7）：

| body | 返回 |
|---|---|
| `{"error":{"code":"c","type":"t"}}` | `"c"` |
| `{"error":{"code":"","type":"t1"}}` | `"t1"`（空串被 `or` 跳过） |
| `{"error":{"code":0}}` | `None`（0 假 → 取 type，也没有 → None） |
| `{"error":"estr"}` | `"estr"` |
| `{"code":"top"}` | `"top"` |
| `notjson` / `[]` | `None` |

Rust 签名 `Option<String>`，但**必须实现 `or` 的 falsy 跳过**：`code` 是 `""`/`0`/`false`/`null` 时视为缺失。
规格 §6.6 的疑问（"空串是否保留 `Some("")`"）答案是**不保留**。`ModelError` 复用同一函数
（agent.py:570），所以这个语义在两处生效。

### 3.8 `0600` 在 Windows 上的等价物

**实测结论**：`auth.json` 在 Windows 上 `os.stat().st_mode & 0o777 == 0o666`。
即 **`chmod(0o600)` 在 Windows 上完全不生效**——CPython 只把它映射成只读位，`600→666` 说明连只读位
都没设。`auth._write_private` 的 `os.open(..., 0o600)` 与 `os.chmod(path, 0o600)` 在 Windows 上都是空操作。
**所以上游的"凭证只有本人可读"在 Windows 上从未成立**，这是必须显式处理的点（不是"优化"）。

Rust 三选一：

| 方案 | 做法 | 评价 |
|---|---|---|
| **A. 目录 DACL 继承（推荐默认）** | 只用 `%USERPROFILE%\.freehand` 的默认继承 ACL；不碰文件 DACL | 默认情况下 `%USERPROFILE%` 只授当前用户 + SYSTEM + Administrators，**实际上就是"仅用户可读"**。零额外代码，零失败面。缺点：若 `FREEHAND_HOME` 指向 `C:\共享\…`，凭证会暴露给所有人 |
| **B. 显式 DACL（推荐用于 `FREEHAND_HOME` 非默认时）** | `SetNamedSecurityInfoW(path, SE_FILE_OBJECT, DACL_SECURITY_INFORMATION \| PROTECTED_DACL_SECURITY_INFORMATION, ...)`，DACL 只含当前用户 SID（`FILE_ALL_ACCESS`）+ `SYSTEM` | 真正的 0600 等价物。要点：① 用 `GetTokenInformation(TokenUser)` 取 SID，不要硬编码；② 设 `PROTECTED_DACL` 断开继承，否则继承的 ACE 仍在；③ 目录也要设（否则新建文件继承宽 DACL）；④ 失败要**降级为警告**（FAT32/网络盘不支持 ACL） |
| C. DPAPI 加密 | `CryptProtectData` 加密内容 | **不要**：改变文件格式，Python 与 Rust 不能共用 `auth.json`，破坏混合运行 |

实现约定：

```rust
#[cfg(unix)]
fn secure_file(path: &Path) -> io::Result<()> {
    fs::set_permissions(path, Permissions::from_mode(0o600))
}
#[cfg(windows)]
fn secure_file(path: &Path) -> io::Result<()> {
    // 默认 HOME 下不动；非默认 HOME 或显式 FREEHAND_SECURE_ACL=1 时调 B
    if std::env::var_os("FREEHAND_HOME").is_some() { set_owner_only_dacl(path) } else { Ok(()) }
}
```

`host_id` 同策略（auth.py:136-147，`urn:uuid:{uuid4}`，原子 + 私有，`strip()` 后必须以 `urn:uuid:` 开头，
否则重新生成）。已实测幂等（附录 A.7）。

**fsync**：`_write_private` 有 `os.fsync`（129），`_atomic_write_json` 没有。Windows 上 `File::sync_all()`
= `FlushFileBuffers`，语义足够。**不要**给 W3a 补 fsync（见 §1.5.2）。

---

### 3.9 Google Cloud / Vertex（0.1.4 新增）

`auth.py:464-522` 用 Google ADC 取 access token，不存自己的凭据：

- `google_credentials_file()`：`GOOGLE_APPLICATION_CREDENTIALS`，否则 Windows `%APPDATA%/gcloud/...`、其它
  `~/.config/gcloud/application_default_credentials.json`；
- `google_installed()`：`find_spec("google.auth")`；
- `google_problem()`：没装库 → `GOOGLE_INSTALL`；环境变量指向不存在文件 → 具体错误；否则没有 ADC → `GOOGLE_LOGIN`；
- `google_token(force_refresh)`：`google.auth.default(scopes=[cloud-platform])` + `creds.refresh(Request())`；
  `DefaultCredentialsError`/`RefreshError` → `NeedLogin`，`TransportError` → `AuthError`（可重试）。

`providers.anthropic_client(..., google=True)` 对 Vertex 地址使用 `AnthropicVertex(access_token, project_id, region)`；
Chat 的 Vertex 预设用同一 token，`auth="google"`。

## 4. 验证方案

### 4.0 总体立场

沿用 [01-alignment.md](../docs/01-alignment.md) 的四级对账。本模块的归属：

| 内容 | 级别 |
|---|---|
| `context_block`、`DISPLAY_NOTE`/`INTERACTIVE_NOTE`、`prompt.md`、会话列表行格式、`sessions` 空态文案 | **L2**（字符串相等） |
| `config.json`/`session.json`/`auth.json`/`models.json` 落盘字节、`indent=1`、转义档 | **L2 的字节扩展**（新增一级"文件字节相等"） |
| 14 步合并的产物、排序、过滤 | L2（结构化相等 + 键序相等） |
| OAuth 请求体/回调响应 | **L3**（假服务器） |
| 压缩切点、`estimate`、`fingerprint` | L1（纯函数） |
| `sessions list` 的 stdout、退出码 | L4 |

**新增一级：L2F（file-byte parity）**。本模块的核心契约是磁盘字节，`assert_eq!(String)` 不够，
必须是 `assert_eq!(fs::read(path), expected_bytes)`。夹具里存 `{"path": "...", "bytes_b64": "..."}`
或直接存 Golden 文件，避免 JSON 里嵌套转义掩盖差异。

### 4.1 夹具生成器要新增的条目

`tools/gen_fixtures.py` 增补（沿用 [01-alignment.md:42](../docs/01-alignment.md) 的"一个文件一块契约"）：

| 夹具 | 生成方式 | 内容 |
|---|---|---|
| `session_prompt.json` | 读 `session.PROMPT` + 三个 NOTE + 4 种组合的拼接结果 | 5 个字符串 + 各自 sha256（附录 A.1 已给基线值） |
| `session_json.json` | 构造 `info` dict（含中文 cwd、worktree、project=null）+ `json.dumps(indent=1)` | 3 组字节 + sha256 |
| `config_json.json` | 调 `new_config` 跑 6 个场景 | 每组：键序数组 + 完整 JSON 文本 |
| `settings_merge.json` | 14 步的 6 组交叉输入/输出 | 见 T-M 系列 |
| `context_block.json` | 构造 home/cwd/skills/mcp/git 的 8 组 | 每组 `context_block` 全文（路径归一化） + sha256 |
| `truncate_chars.json` | 40000/40001/40002 的 ASCII 与 CJK 用例 | 全文 + 长度（码点/字节） |
| `clip_title.json` | 12 组边界 | 输出字符串数组 |
| `compaction_prepare.json` | 10 组 items/keep_tokens | `prepare` 的返回或 None |
| `compaction_validate.json` | 20 组非法/合法值 | 异常类名 + 文案 |
| `estimate.json` | 8 组（含图片、`id` 跳过、代理对） | int |
| `error_code.json` | 7 组（附录 A.7 的用例） | `str \| None` |
| `auth_flow.json` | 假服务器跑 `login`/`access_token` 的 5 组 | 请求体字段序 + 回调响应字节 + 最终 `auth.json` 字节 |
| `sessions_list.json` | 造 5 个会话（不同 asked/turns/坏 meta） | stdout 逐行 |

**路径归一化**（[01-alignment.md:110](../docs/01-alignment.md) 的要求）：所有进入文本的绝对路径在 dump 前
替换为 `<HOME>` / `<CWD>` / `<ROOT>`。已实测的黄金样本（附录 A.1-A.4）就是这样得到的。

### 4.2 逐项测试表

#### A. 会话生命周期（`freehand-session::lifecycle`）

| 编号 | 被测行为 | 方法 | 判定 | 出处 |
|---|---|---|---|---|
| T-S1 | 创建只产出 `prompt.md`/`config.json`/`session.json` 三个文件 | 注入固定 clock + 随机后缀，`create()` 后列目录 | 文件名集合相等；`log/`、`.state/` **不存在** | session.py:433-461；agent.py:702-706 |
| T-S2 | 会话 ID 格式 | 固定 clock + `rand6="abcdef"` | `== "20261203-150000-abcdef"`；同秒两次创建 ID 不同 | 435 |
| T-S3 | `cwd=None` 时的工作目录 | 调 `create(None, project=True)` | `project=False`；`cwd == home/workspaces/<sid>` **已 resolve**；`cwd` 目录被创建；`session.json.project == null` | 438-442、455-456 |
| T-S4 | `prompt.md` 四种组合 | `web × interactive` 四种 | 与 `session_prompt.json` 逐字节相等；`web && !interactive` 也测（上游实际不产生，但函数允许） | 443-445 |
| T-S5 | `project_instructions` 的三条闸 | ① `trust()` 返回 True/False/None ② overrides 显式给值 ③ `project=False` | ① 写入 True/False ② overrides 赢（`setdefault`） ③ 强制 False 且 `workdir` 被改写 | 451-453 |
| T-S6 | `session.json` 字段与编码 | 中文 cwd + worktree + project=null | 字节相等；中文为 `\uXXXX`；`created` 形如 `…T15:00:00+0800`（**无冒号**） | 455-460、111 |
| T-S7 | `info()` 的派生字段 | 造 meta.json/messages.json 的 6 种组合（都有/缺一/meta 空/records 空/坏 JSON/time 非法） | `turns`/`updated`/`asked`/`has_messages`/`title` 逐一相等；`asked==0.0` 时回落 `updated` | 469-491 |
| T-S8 | `updated` 取哪个 mtime | meta 空 dict vs 非空 | 前者取 `session.json` mtime，后者取 `meta.json` mtime | 479 |
| T-S9 | 列表过滤与排序 | 5 个会话：`turns=0&has_messages=false`（应排除）、asked 相同两个、asked 为 0（回落 updated）、asked 为 NaN | 只出 4 个；相同 asked 保持 `read_dir` 顺序（稳定排序）；NaN 不 panic | 521-529、487 |
| T-S10 | `for_cwd` | 3 个不同 cwd + 1 个非 interactive | `interactive_only=true` 时只出自 cwd 的 interactive | 751-758 |
| T-S11 | `find(prefix)` | 0 个 / 1 个 / 2 个匹配 | `None` / `Some` / `None` | 532-535 |
| T-S12 | `trash` 移到 trash | ① 目标不存在 ② 目标已存在 ③ `session.lock` 存在且被锁 ④ Windows 默认模式 | ① `trash/<id>` ② `trash/<id>-<epoch>` ③ Unix 拒绝（与上游同）/ Windows 拒绝（`LockFileEx`，新增语义） ④ 不崩（上游 ImportError 差异登记） | 593-612 |
| T-S13 | `trash` 是"移走"不是删除 | 移走后 `sessions/<id>` 不存在、`trash/<id>` 内容完整 | 内容哈希相等；可原路移回 | 594-595 |
| T-S14 | `set_title` 不丢未知键 | `session.json` 手加 `{"x": 1}` 后 `set_title` | 输出仍含 `"x": 1`，且中文被转义（A 档） | 615-619 |
| T-S15 | `first_user_text` | ① 正常 ② 首条无 user ③ **只有 context 块** ④ Chat 的裸字符串 content ⑤ 多行取首行 | ①②④⑤ 相等；③ **不 panic**（返回 `""`，差异登记） | 494-507 |
| T-S16 | `clip_title` | 12 组（短/恰好 80/81/无空格/中文/空格在 39/40/41 位/尾随标点） | 与 `clip_title.json` 相等，长度按码点 | 510-518 |

#### B. 设置合并（`freehand-session::settings`）

| 编号 | 被测行为 | 方法 | 判定 | 出处 |
|---|---|---|---|---|
| T-M1 | 基线 | 无 config.json，无 overrides | 键序与附录 A.2 场景 A 完全相同（12 键），`context_window=500000` | 395-430 |
| T-M2 | 设置层过滤：provider 不一致时 | `settings.provider="anthropic"`，会话 name 仍 `openai-responses` | 9 个 `PROVIDER_SETTINGS` 键**全部跳过**，其余 12 个生效 | 415-416 |
| T-M3 | `model_options` 生效 | options 键**等于**会话 model | `context_window`/`max_output_tokens`/`request_extra` 取自 options；`None` 值被跳过、`false`/`0`/`""` 保留 | 224-234 |
| T-M4 | `model_options` 不匹配 | options 键 ≠ model | per-model 项不生效，`context_window` 取 `CONTEXT_WINDOWS`（附录 A.2 场景 B：1050000，不是 111） | 231-233 |
| T-M5 | gateway 路由三支 | `claude-` / `gemini-` / 其它 各一次 | provider 与 `api_base` 正确；`api_base` 尾 `/v1` 在 claude 分支被剥；**键序**按 §1.3 表 | 169-181 |
| T-M6 | 坏 config.json 的四档文案 | 不存在/不可读/非法 JSON/非 object/compaction 非法 | 四档前缀与句式相等；行列号差异登记 | 126-149 |
| T-M7 | `overrides` 最高 | `overrides: {provider, model, context_window}` 同时给 | 全部覆盖；第 13 步 `setdefault` 不覆盖显式值（第 14 步只收敛 effort） | 428-429 |
| T-M8 | 交互会话三键 | `interactive=true` + settings 里 `progress_updates:false` | `max_turns=null`、`reasoning_summary="auto"`、`progress_updates=false`（**尊重设置**） | 418-421 |
| T-M9 | `retry_budget_s` 与条件 `api_base` | RESPONSES vs CHAT | RESPONSES 含 `"api_base"` 且 `retry_budget_s: null`；CHAT **无** `api_base` 键 | 409-414、29 |
| T-M10 | `save_setting` 不覆盖坏文件 | 写入非法 JSON 后调 `save_setting` | 返回 `Err(SettingsError)`，**文件字节不变** | 237-243 |
| T-M11 | `save_session_setting` 三道闸 | ① `connection_id` 不匹配 ② `gateway` 不同 ③ identity 不同 | 三种情况都"静默返回、文件不变" | 246-260 |
| T-M12 | W3a 写盘 | `write_settings` | tmp 名匹配 `^\.config\.json\.\d+\.[0-9a-f]{6}\.tmp$`；内容 B 档 + 尾随 `\n`；**无** fsync（用 strace/ETW 或代码审查） | 199-203 |
| T-M13 | `sync_connection` | 有 `active_connection` + `connections[cid]` | `profiles[cid].config` 快照 12 个 `CONNECTION_SETTINGS` 键 | 211-219 |

#### C. `<context>` 块（`freehand-session::context`）

| 编号 | 被测行为 | 方法 | 判定 | 出处 |
|---|---|---|---|---|
| T-C1 | 完整块逐字节 | 附录 A.1 的构造（home AGENTS.md + skills + mcp + 非 repo cwd） | 字节相等，sha256 `ae06f7c1…`（归一化后） | 878-900 |
| T-C2 | 结尾两换行 | 任意块 | `ends_with("</context>\n\n")` | 900 |
| T-C3 | 空环境 | 无 AGENTS.md、无 skills、无 mcp、非 repo | 只有 `<environment>` 一个 part；`"\n</context>\n\n"` 前无多余空行 | 883、900 |
| T-C4 | 40000 码点边界 | 40000/40001/40002 ASCII；20001 CJK | 40000 不截；40001 截到 40000+标记；20001 CJK **不截**（60003 字节） | 887-889 |
| T-C5 | 截断标记格式 | 40001 ASCII | 标记为 `\n…[truncated; full file: {abs_path}]`，整段 `strip()` 后**无尾随换行** | 889 |
| T-C6 | `project=False` 只跳项目文件 | 仓库里放 root/AGENTS.md 与 cwd/AGENTS.md | True 时两个 part；False 时**零个**，但用户级 AGENTS.md 仍在 | 885-886 |
| T-C7 | 项目文件顺序 | repo/a/b 三层各一份（含 CLAUDE.md） | root 先，cwd 最后；同目录 AGENTS.md 优先；**不含 root 之上** | 798-809 |
| T-C8 | git 命令安全参数 | 拦截 `git` 调用 | argv 前 3 项为 `git -c core.fsmonitor=false`；timeout 5s | 764-773 |
| T-C9 | `<skills>` 文本 | 1 个技能 + 多行 `>` description | 句子为 `Read a file when your task matches its description.`（**一个空格**，源码硬换行被拼掉）；行格式 `- {name}: {desc} ({abs_path})` | 893-895 |
| T-C10 | 技能覆盖顺序 | home 与 project 同名技能 | 项目赢；位置保留 home 插入点 | 862-875 |
| T-C11 | `front_matter` 边界 | `>`/`|`/`>-`/`|-`、引号、无冒号、`#` 注释、缩进续行、缺首尾 `---` | 8 组与期望相等 | 830-849 |
| T-C12 | `<mcp_servers>` 文本 | 2 个 server（command / url）+ 1 个 `{}` | 只出 2 个；`{command}` = `own_command()+" mcp"`；`'<JSON arguments>'` 的单引号保留 | 896-899、mcp.py:437-442 |
| T-C13 | `environment` 的 `os` 行 | mock `platform.system/release/mac_ver/machine` | Darwin → `macOS 14.5.0`；Linux → `Linux 6.8.0-…`；Windows → `Windows 10` | 812-821 |
| T-C14 | `$SHELL` 缺失 | 清空 env | `shell: sh (commands run in bash -lc)` | 815-816 |
| T-C15 | 非法 UTF-8 AGENTS.md | 写 `\xE0\x80\xFF` | 与 Python 的 `errors="replace"` 输出相等（若不等，见 §1.4.2 的自主实现条款） | 887 |

#### D. OAuth（`freehand-runtime::auth`）

**公共装置**：假授权服务器 + 假浏览器。脚本见附录 A.7，可直接改写为 Rust 测试夹具。
判定"请求体逐字段相等"时注意表单**字段顺序**：授权 code exchange 为
`grant_type, client_id, code, code_verifier, redirect_uri, resource`（367-369）；刷新为
`grant_type, client_id, refresh_token, resource`（211-213）——刷新**不带 scope**（213 注释）。

| 编号 | 被测行为 | 方法 | 判定 | 出处 |
|---|---|---|---|---|
| T-A1 | 首次登录全流程 | 假 server：authorize 参数 → 回调 → code exchange | `first=true`；`client_id` 取自**回调 query**；`auth.json` 字节相等（**A 档**：`json.dumps(indent=1)` 默认 ASCII 转义，auth.py:358） | 325-387、134 |
| T-A2 | 授权 URL 参数与顺序 | 捕获 URL | 参数逐个相等，顺序同 §3.3；`agent_name_hint=Freehand` 仅首次 | 337-346 |
| T-A3 | PKCE | 假 server 校验 `S256(verifier)` | verifier 43 字符；challenge 与 URL 一致；不匹配则 server 400 → `AuthError` | 333、339 |
| T-A4 | 端口回退 | 先占用 1455 再 `login(port=1455)` | 成功，且 `redirect_uri` 用**实际**端口 | 288-295 |
| T-A5 | state 不匹配 | 回调带错 state | 400 + 文案；`login` 超时或 `error`；服务器仍可继续服务 | 275-276 |
| T-A6 | 三种回调错误 | `error=access_denied` / 缺 `code` / 未知路径 | 文案逐字；缺 code 时 `q` 被改写成 `{"error":"missing_code"}` | 272-282 |
| T-A7 | 首次未拿到 issued client_id | 回调不带 `client_id` 或仍为 `dynamic_agent_client` | `AuthError("registration incomplete: …")` | 364-365 |
| T-A8 | reauth 换了账号 | subject 不同 | `AuthError("signed in as a different account; …")` | 376-377 |
| T-A9 | ID token 五项校验 | iss/aud/exp(-60)/nonce/sub 各造一次失败 | 五条文案逐字；`exp` 用 `now-61` 与 `now-59` 各一次 | 307-322 |
| T-A10 | 刷新快路径 | `expires_at-300 > now` | **0 次**请求 | 199 |
| T-A11 | 300s 边界 | `expires_at-300 == now`；`== now+1` | 前者刷新（1 次），后者不刷新 | 199、207 |
| T-A12 | 双检：别人刷新过 | `force_refresh=true` + `fresh` + token 变了 | **0 次**请求，返回别人的 token | 208-209 |
| T-A13 | 双检：没被刷新过 | `force_refresh=true` + `fresh` + token 未变 | 1 次请求 | 208 |
| T-A14 | terminal error | server 返回 `invalid_grant` | `NeedLogin`；`_clear_tokens` 只删 4 键；`auth.json` 已保存 | 216-219、228-230 |
| T-A15 | 非 terminal HTTP 错误 | 500 + `{"error":{"type":"server_error"}}` | `AuthError`，文案含 `HTTP 500, server_error` | 220 |
| T-A16 | 网络错误类名 | 注入 `URLError`/超时/JSON 解码失败 | 文案 `token refresh failed (URLError)` 等，**类名**要映射 | 221-222 |
| T-A17 | token 响应缺字段 | 缺 `access_token`/`refresh_token`/`expires_in` | 三条文案；`expires_in: 0` 也算缺失 | 235-237 |
| T-A18 | scope 为空保留旧值 | 刷新响应无 `scope` | `scopes` 与 `plan_usage` 不变 | 238 |
| T-A19 | `error_code` 七组 | 附录 A.7 | 逐组相等（含 `""`/`0` 的 falsy 跳过） | 76-86 |
| T-A20 | `host_id` | 首次生成 / 已存在合法 / 内容非法 | `urn:uuid:` 前缀；幂等；非法则重写（0600/ACL） | 136-147 |
| T-A21 | `auth.json` 权限 | 创建后检查 ACL | Unix `0o600`；Windows：默认 HOME 下"仅当前用户+SYSTEM"（用 `icacls` 断言，**不能**用 `st_mode`，实测为 0666） | 122-131 |
| T-A22 | 损坏 auth.json | 写非法 JSON | `load()` 抛（**不吞**）；`api_keys()` 返回 `{}`（**吞**） | 113-120、160-164 |
| T-A23 | `logout` 退避 | server 连续 500 三次 | 间隔 1s/2s/3s；3 次后仍 `_clear_tokens` + `save`；返回 `false` | 390-413 |
| T-A24 | `logout` 4xx 不重试 | server 返回 400 | 立即 break，只 1 次请求 | 405-407 |
| T-A25 | `has_login` 要求 plan_usage | 有 refresh_token 但 scope 缺 plan scope | `false` | 153-155 |

#### E. 压缩（`freehand-runtime::compaction`）

**公共样本**（附录 A.8，已实测）：10 条的会话，
`[U("task A"), reasoning, A("done 1"), function_call(call_1), function_call_output(call_1),
U("[harness] note"), U("task B"), A("reply B"), function_call(call_2), function_call_output(call_2)]`。

| 编号 | 被测行为 | 方法 | 判定 | 出处 |
|---|---|---|---|---|
| T-P1 | 切点基本语义 | 上样本，`keep_tokens=1` | `cut=7`；`history=[0..5]`；`prefix=[6]`；`kept=[7,8,9]` | 170-202 |
| T-P2 | 保护 tool call 组 | `pending` 非空（截掉最后一条 output） | 返回 `None`（**拒绝压缩**） | 187-188 |
| T-P3 | 不切断 assistant 组 | reasoning/text/call 三件组，切点不得落在组中间 | `valid` 不含 2、3、8（`continuation` 生效） | 179-184 |
| T-P4 | `[harness]` 不算用户起点 | index 5 是 `[harness] note` | 5 不在 `valid`；`turn_start` 取 6 | 165-167 |
| T-P5 | 滚动摘要识别 | 首条是 `PREFIX+…+SUFFIX` | `start=1`，`previous="OLD SUMMARY"`，`history` 从 1 开始 | 171-173 |
| T-P6 | 半包裹不算摘要 | 首条只有 `PREFIX` 一半 | `start=0`，`previous=""`，首条留在 `history` | 172 |
| T-P7 | `split` 分支 | T-P1 样本 | `split=true`（cut=7 不是 user_start，turn_start=6<7） | 200-202 |
| T-P8 | `split` 的反例 | 让 cut 落在 user_start 上 | `split=false`，`prefix=[]`，`history=[start..cut)` | 200-201 |
| T-P9 | 至少切一条 | `start=0`，唯一候选是 0 | `None`（`start < i` 严格） | 195 |
| T-P10 | `keep_tokens` 累加语义 | 尾部 3 条 estimate 和恰好 == keep_tokens | `target` 停在使累计达标的**最后一个**索引 | 189-194 |
| T-P11 | `estimate` | 8 组（`true`/`false`/`null`→0；`abcd`→1；`abcde`→2；图片 dict→1200；`id` 键跳过→0；嵌套 list） | 逐组相等 | 111-123 |
| T-P12 | `threshold` 的 bool | `context_window=true` | `1`（`isinstance(True,int)`，limit=max(1,1-16384)） | 96-98 |
| T-P13 | `threshold` 的 float | `context_window=1000000.0` | `None`（float 不被 `isinstance(int)` 接受） | 96-98 |
| T-P14 | `threshold` 的 fixed 与 limit | `window=100000, reserve=16384, fixed=50000` / `fixed=200000` | `min(fixed, limit)` → `50000` / `83616` | 97-98 |
| T-P15 | `validate` 键集 | 未知键 / `enabled=1` / `threshold_tokens=true` / `model_overrides` 结构错 | 五条文案逐字 | 54-82 |
| T-P16 | `settings` 精确匹配 | `provider/model` 命中与不命中 | 命中才覆盖三个 budget；`provider` 缺省 `openai-responses`，`model` 缺省 `""` → 键为 `"openai-responses/"` | 85-90 |
| T-P17 | `settings` 的 `None` provider | `cfg["provider"]=null` | 键为 `"None/model"`（Python `str(None)`，**不是** `unwrap_or` 的默认值） | 88 |
| T-P18 | `fingerprint` 保序 | 同内容不同键序的两个对象 | **相同**（`sort_keys=True`）；这是 checkpoint 能复用的前提 | 126-127 |
| T-P19 | `context_tokens` 锚点 | 有 `compaction_usage` 且 prefix/request 都匹配 | `baseline.tokens + estimate(items[count:])`；任一不匹配 → 全量估算 | 135-143 |
| T-P20 | 摘要串逐字节 | `prompt(items, provider, previous, split)` 四种组合 | 与附录 A.8 相等；`<previous-summary>` 段仅 previous 非空 | 239-243 |
| T-P21 | `serialize` | reasoning 跳过 / function_call / 2000 截断 / content 空跳过 / role 缺省 user | 逐条相等；截断文案 `\n[... {n} more characters truncated]` | 205-236 |
| T-P22 | 写回形态 | compaction 成功后 items | `[user([input_text PREFIX+summary+SUFFIX]), *kept]` | agent.py:1446-1447 |
| T-P23 | 滚动更新 | 连续压缩两次 | 第二次的 `previous` 是第一次的 summary，**不是**叠加两份摘要 | 171-173 |
| T-P24 | 摘要被拒 | 空/有 tool call/refusal/status≠completed | `ValueError("the summary was empty, incomplete, refused, or contained tool calls")` | agent.py:1451 附近 |
| T-P25 | 并发编辑优先 | 摘要完成后 transcript 被改 | `compaction_failed("the transcript changed while summarizing; kept the edit")`，不覆盖 | agent.py:1451-1455 |
| T-P26 | 不降反升则放弃 | summary 太短或 replacement 更大 | `compaction_failed("the summary would not reduce the context")` | agent.py:1448-1450 |

### 4.3 必须注入的东西

| 对象 | 注入点 | 原因 |
|---|---|---|
| Clock | `new_session_id`、`created`、`saved_at`、`expires_at`、`trash` 的重名后缀、`updated` | 时间进字节（[01-alignment.md:107](../docs/01-alignment.md)） |
| RNG | sid 的 6 位 hex、`uuid4`、PKCE verifier、state/nonce、`host_id` | 同上（108） |
| HOME | 每个测试一个临时根，dump 前替换为 `<HOME>` | 绝对路径进文本（110） |
| `git` | PATH 里放一个记录 argv 的假 `git`，或直接 mock `git_root` | T-C8 要断言安全参数 |
| HTTP | 假授权服务器 + 假浏览器回调 | 永不调真实 API（[01-alignment.md:161](../docs/01-alignment.md)） |
| 平台信息 | `platform.system/release/machine`、`$SHELL` | `environment()` 的 4 行都在文本里 |

### 4.4 跨平台验证矩阵

| 用例 | WSL2/Linux | Windows 原生 | 备注 |
|---|---|---|---|
| T-S1…T-S16、T-M1…T-M13、T-C1…T-C15、T-P* | 与 Python 逐字节 | 同左 | 共有语义，零回归（[05-plan.md:168](../docs/05-plan.md)） |
| T-A1…T-A25 | 同左 | 同左 | 假服务器走 loopback，两端都可 |
| T-A21 权限 | `0o600` 断言 | **ACL 断言**（`icacls` / `GetNamedSecurityInfo`），不能用 `st_mode` | 实测 Windows `st_mode=0666` |
| T-S12 锁（终态） | 拒绝（被锁时） | 拒绝（`LockFileEx`） | Windows 加锁是**新增语义**（上游 Windows 无锁），显式登记 |
| 设置锁并发 | 两进程各改一键，结果无丢失 | **无锁模式下有丢失**（与上游一致） | 用这个用例证明"默认模式真的是对齐的" |
| `os.replace` 被占用 | 成功（Linux 允许） | `PermissionError` | 上游行为差异，测"失败路径"不测"成功路径" |

### 4.5 诚实清单：不可自动对账的部分

| 项 | 原因 | 处理 |
|---|---|---|
| `SettingsError` 里的行列号 | serde_json 与 CPython 的列计数规则不同 | 只断言前缀与后缀，行列号单独一条"允许差异"断言 |
| `jwt_claims` 的 `({exc})` | Python 异常文本无法复刻 | 断言前缀 `malformed ID token (` |
| `git_root` 在 Windows 的路径写法 | `git` 输出正斜杠，但 `Path` 字符串在 Rust 是 `\` | 归一化分隔符后比较；或断言"斜杠方向一致" |
| `platform.release()` 在 Win11 返回 `10` | 真机相关 | 夹具里归一化为 `<OS_RELEASE>` |
| `errors="replace"` 的 U+FFFD 数量 | Python 按字节、Rust 按 maximal subpart | 见 §1.4.2，先测，不等则自定义 |
| 排序中 `NaN` 的相对位置 | Python 行为未定义 | 只断言"不 panic + 集合相等" |
| 跨盘 `trash` | 需要两块盘 | 用 mock 让 `rename` 返回 `EXDEV`，断言回退路径 |
| 锁的真实跨进程效果 | 需要两个进程 | 用子进程 + 信号同步；不能在同一测试进程内验证 |

---

## 5. 最容易写错的 5 点

### 5.1 码点 vs 字节（后果：模型可见文本被静默截断）

三处用 `len()`（码点）而 Rust 默认 `.len()` 是字节：

| 位置 | 判定 | 错误实现的后果 |
|---|---|---|
| `context_block` 的 40000（session.py:1054） | `text.chars().count() > 40000`，切点 `chars().take(40000)` | 中文 AGENTS.md（3 字节/字）会被提前到约 13333 字；更糟的是 `&text[..40000]` 在非字符边界 **panic** |
| `compaction.estimate` 的 `(chars+3)//4`（compaction.py:111-123） | 每个字符串 `chars().count()` | token 估算偏大 3 倍（中文），阈值提前触发压缩 → 上下文被无故丢掉 |
| `clip_title` 的 80（session.py:667-675） | 码点下标 + `rfind(" ")` 按字符位置 | 标题被拦腰截断在 UTF-8 中间（若用字节切片则 panic） |

补充：`skills` 的 `[:8000]`（session.py:1032）与 `description[:500]`（873）同样是码点；
`serialize` 的 `output[:2000]`（compaction.py:229-230）也是。**一条测试用例覆盖不了**——
每条都要有 CJK 用例，因为 ASCII 用例在两边都通过。

### 5.2 `DISPLAY_NOTE` 的源码硬换行（后果：模型看到的系统提示与上游不同）

`session.py:33-39` 是 Python 隐式字符串拼接，**换行位置由源码排版决定**，不是语义换行：

```python
DISPLAY_NOTE = ("\n## Displaying images\n\n"
                "In the web and desktop interfaces, show a local image in your reply with "
                "`![description](path/to/image.png)`.\n"
                "Paths can be absolute or relative to the working directory. Images must be in the working directory, "
                "session directory,\n"                       # ← 硬换行在这里
                "or system temporary directory. Adding an image to your transcript lets you inspect it; it does not "
                "display it in your\nreply.\n")                # ← 还有这里
```

实测（附录 A.1）：378 字符 / 378 字节，sha256 `6a05d3e5…`。**两处行内硬换行 + 一个尾随换行**：

```text
…must be in the working directory, session directory,⏎
or system temporary directory. Adding an image to your transcript lets you inspect it; it does not display it in your⏎
reply.⏎
```

若 Rust 侧照 README 或规格的散文重排成一段，`prompt.md` 字节立刻不同，而这是**模型可见输入**
（[README.md:29](../docs/README.md) 的第一原则）。同理 `INTERACTIVE_NOTE`（40-42）是 154 字符的单行，
`\n` 在首尾。两者相接时中间会有一个空行（各自以 `\n` 开头），这是原行为，不要"修正"（规格 §5.3）。

验证手段：把这两个常量连同 `prompt.md` 做成 `session_prompt.json` 夹具，**逐字节**断言，
并在 PR 里贴 sha256。不要用 `assert_eq!` 比肉眼可读的多行字符串字面量——IDE 的自动格式化会改掉它们。

### 5.3 `isinstance(window, int)` 把 `true` 当 1（后果：每轮都压缩）

`compaction.py:96`：

```python
window = cfg.get("context_window")
if isinstance(window, int) and window > 0:
    limit = max(1, window - resolved["reserve_tokens"])
```

Python 的 `bool` 是 `int` 的子类，所以 `context_window: true` 会进入分支，算出
`limit = max(1, 1 - 16384) = 1`，而 `threshold()` 返回 1 → **每一轮都判定"超过阈值"**，
压缩被反复触发（把历史反复摘要成一份，成本上升、信息丢失）。实测：
`threshold({"context_window": True}, DEFAULTS) == 1`（附录 A.8）。

Rust 的对齐写法必须显式区分：

```rust
let window = cfg.get("context_window");
let window_is_int = match window {
    Some(Value::Number(n)) => n.is_i64() || n.is_u64(),   // Float 变体返回 false
    Some(Value::Bool(_)) => true,                         // ← 复刻 Python 的怪癖
    _ => false,
};
if window_is_int { /* true 当 1；整数按 n 取值 */ }
```

`1.0`（float）**不**进入分支（实测返回 `None`）。这里有个好消息与一个坑：

- **好消息**：默认配置的 `serde_json` 能区分 `1000000` 与 `1000000.0`——`Number` 内部是
  `PosInt(u64)` / `NegInt(i64)` / `Float(f64)` 三态，`is_i64()/is_u64()` 只对前两者为真。
  Python 的 `json.dumps` 也把 `int` 写 `1000000`、`float` 写 `1000000.0`，所以**夹具往返后仍然可区分**，
  不需要额外机制。
- **坑**：不要为了"保留精度"去开 `arbitrary_precision`。它把数字存成原始字符串，会改变
  `Number` 的比较与 `as_f64()` 路径，还可能影响其它模块（pricing 表）的浮点等价断言。
  用默认 feature 即可，只需在代码里显式写 `is_i64() || is_u64()` 而不是"是数字就当真"。
- 构造侧同样要小心：`Value::from(1_000_000.0f64)` 会产生 Float，用 `Value::from(1_000_000i64)`
  才是 PosInt。工具代码里别把整数先转 f64。

必须有一条夹具专门测它（T-P13）。

同类 falsy 陷阱（都在 §1.2 的表里，但后果各不同）：
- `err.get("code") or err.get("type")`（auth.py:85）：`code: ""` 必须退到 `type`；Rust 用
  `Option<String>` 直接返回 `Some("")` 会让"token 失效"判定失败（`""` 不在 terminal 集合里），
  结果是刷新失败却不提示重新登录。
- `data["asked"] or data["updated"]`（session.py:487）：`asked == 0.0` 要用 mtime；
  写成 `Option` 判断会让"从未发过消息的会话"排到最前而不是按 mtime。
- `model_defaults` 的 `(overrides or {}).get(k, config.get(k))`（session.py:424-425）：这是
  `dict.get` 的"键不存在"语义，**不是** `or`。写成 `or_else` 会让显式 `null` 被当成缺失而回落。

### 5.4 JSON 档位与键序（后果：磁盘字节全线不一致，且不易察觉）

三个独立的坑叠在一起：

1. **`serde_json` 默认按字母序**（`BTreeMap`）。`config.json` 的键序是"初始 6 键 + 设置层遍历序 +
   路由 + 交互三键 + 三个派生键 + overrides"，已实测的具体顺序见附录 A.2。用默认 feature 会让
   `provider` 之前的键全部重排。**必须全域开 `preserve_order`**。
2. **`ensure_ascii` 没有等价物**。A 档要求 `😀` → `"\ud83d\ude00"`（**代理对**）、`U+2028` → `"\u2028"`、
   `U+007F` → `"\u007f"`。serde_json 直接输出 UTF-8。手写 escape 时最容易漏的是**增补平面要转两个
   UTF-16 code unit**，以及"控制字符两档都要转义、`/` 两档都不转义"。
3. **同一个文件有两种档位**。`config.json` 首次由 `create` 写（A 档，session.py:573），之后由
   `write_settings` 改写（B 档，202）；`meta.json` 在 `fork` 里是 A 档（581）、在 `save_meta` 里是 B 档
   （agent.py:1059-1061）。写成"每个文件一个策略"的枚举就会错——**策略属于"写入点"，不属于"文件"**。

后果的隐蔽性：`\u4e2d` 与 `中` 在 JSON 语义上完全等价，任何"解析后比较"的测试都会通过；
只有**字节比较**能发现。所以 L2F 夹具是必须的，不能只做结构化断言。

另一条 `preserve_order` 的副作用：开启后 `Map` 是 `IndexMap`，而 `serde_json::Value` 的 `PartialEq`
**不比较键序**。所以 `assert_eq!(actual_value, expected_value)` 永远发现不了键序错误——
测试必须落在 `serde_json::to_string(&value)` 或落盘文件的字节上。这一点和 `compaction.fingerprint`
的 `sort_keys=True`（compaction.py:126-127，"键序无关"是它的正确语义）恰好相反，别把两者混为一谈。

附带一条：`sha256` 类字段（`meta["transcript_sha"]`，agent.py:992）是对**文件字节**求的，
档位一变 sha 就变，`sync()` 会误判"另一个进程写过"，进而触发一次无谓的 `load_state()`。

### 5.5 写盘策略与 Windows 文件语义（后果：并发丢数据 / 登录卡死 / 删除崩）

四条互不相同的策略（§1.5.2）**不能统一**，因为每一条的"缺陷"都是被依赖的：

- W2 的固定 tmp 名（`transcript.json.tmp`）是**有意留下的简单实现**，`sync()` 的 sha 比对就是为它兜底；
  改成唯一 tmp 名更安全，但会让"两个进程撞 tmp"这条路径消失，且掩盖了真正的竞态。
- W1 完全非原子，半截 `session.json` 会让会话从列表消失（`info()` 吃掉 `ValueError`，469-472）——
  这是可观测行为。
- W3b 多一次 `chmod` 与 `fsync`，W3a 两者都没有。统一之后崩溃恢复的文件形态会变。

Windows 上的三条实测约束：

| 约束 | 实测 | 踩了会怎样 |
|---|---|---|
| `os.replace`/`fs::rename` 不能覆盖被打开的文件 | `PermissionError [WinError 5]` | 若"顺手"加重试循环，会把一次失败变成卡顿；上游是一次就失败 |
| 目录 rename 可以 | OK | `trash()` 可以用 rename；但**跨盘不行**，`shutil.move` 有 copy+delete 回退，`fs::rename` 没有 |
| `chmod(0o600)` 无效 | `st_mode == 0o666` | 以为"凭证已私有"，实际所有本机用户可读（§3.8 方案 A/B） |

另外两个与"锁"直接相关的失败模式（§2）：
- **`trash()` 里的裸 `import fcntl`**（session.py:596）在 Windows 上是 `ImportError`，不是"锁没生效"。
  照抄这一行会让 Web UI 的删除功能在 Windows 上必崩。
- **Windows 上上游从不加锁**。本实现**无条件加锁**：两个 Freehand 从"可能互相覆盖"变成"第二个报错"，
  用户在 Windows 上从没见过的 `SessionBusy` 会突然出现——这会改变已有的工作流（比如一个 GUI 一个 CLI
  同时看同一个会话）。立即裁决（2026-12-08）：**接受该行为，作为显式新增语义**（比丢数据风险小），
  写进 `--help`/CHANGELOG 与 `docs/11 A-M9-04`，不在运行期提供开关。

---

## 附录 A：可复现的实测记录

环境：Windows 11，Python 3.13.13，`PYTHONPATH` 指向 `E:\Agent\FreeHand\src`，
所有脚本用 `python -B`（不产生 `__pycache__`）。临时根为 `%TEMP%\fh-golden\`。

### A.1 提示词常量

| 常量 | 字符数 | 字节数 | sha256 |
|---|---|---|---|
| `PROMPT`（`prompt.md`） | — | **1152**（7 行） | 见 `prompt.json` 夹具 |
| `DISPLAY_NOTE` | 378 | 378 | `6a05d3e55b118c1a81c60f22392679c7262b18b11973ed50ec5e7aabc4afbc6a` |
| `INTERACTIVE_NOTE` | 154 | 154 | `a0029455ecaa5fd5591c86d6125a1a9aaa0521e727275f2f3bbdaa3cc89724ef` |

`DISPLAY_NOTE` 的精确 repr（**单行**，`\n` 才是换行；此处不折行，横向滚动查看）：

```text
'\n## Displaying images\n\nIn the web and desktop interfaces, show a local image in your reply with `![description](path/to/image.png)`.\nPaths can be absolute or relative to the working directory. Images must be in the working directory, session directory,\nor system temporary directory. Adding an image to your transcript lets you inspect it; it does not display it in your\nreply.\n'
```

用 `⏎` 标注后（**全部**换行点，共 8 处）：

```text
⏎## Displaying images⏎⏎In the web and desktop interfaces, show a local image in your reply with `![description](path/to/image.png)`.⏎Paths can be absolute or relative to the working directory. Images must be in the working directory, session directory,⏎or system temporary directory. Adding an image to your transcript lets you inspect it; it does not display it in your⏎reply.⏎
```

其中第 5、7 处（`session directory,⏎`、`in your⏎`）是 §5.2 说的"源码硬换行"，不是语义分段。

### A.2 `new_config` 的三个场景

**场景 A**（无设置、无 overrides、非交互）键序：

```text
provider, model, reasoning_effort, workdir, auth, api_key_env, retry_budget_s, api_base,
gateway, connection_id, model_defaults, context_window
```
```json
{
 "provider": "openai-responses",
 "model": "gpt-6.1-sol",
 "reasoning_effort": "high",
 "workdir": "<CWD>",
 "auth": "auto",
 "api_key_env": "OPENAI_API_KEY",
 "retry_budget_s": null,
 "api_base": "https://api.openai.com/v1",
 "gateway": null,
 "connection_id": "current",
 "model_defaults": {"reasoning_effort": "high", "context_window": null,
                    "max_output_tokens": null, "request_extra": null},
 "context_window": 500000
}
```

**场景 B**（settings 含 `provider/model/reasoning_effort/model_options/compaction/progress_updates/zzz_unknown`，
交互会话）键序：

```text
provider, model, reasoning_effort, workdir, auth, api_key_env, retry_budget_s, api_base,
model_options, compaction, progress_updates, max_turns, reasoning_summary,
gateway, connection_id, model_defaults, context_window, max_output_tokens, request_extra
```
关键取值：`model="gpt-6.2-sol"`、`reasoning_effort="low"`、`context_window=1050000`（**不是** options 里的 111）、
`max_turns=null`、`reasoning_summary="auto"`、`progress_updates=false`、`zzz_unknown` 不出现。

**场景 C**（gateway + `overrides.model="vendor/claude-opus-5-5"`）：

```text
provider="anthropic", model="vendor/claude-opus-5-5", api_base="http://127.0.0.1:4000",
auth="api_key", api_key_env="GW_KEY", accounts={"A":"x"}, gateway={api_base,api_key_env,accounts}
```

### A.3 截断边界

| 输入 | 段字符数 | 段字节数 | 结论 |
|---|---|---|---|
| `"a"×40001` | 40086 | 40088 | 截到 40000 + 86 字符标记；尾部 `…/AGENTS.md]` |
| `"中"×20001` | 20003 | 60005 | **未截断**（码点 20001 < 40000），字节数远超 40000 |

### A.4 git 链与技能目录

仓库 `repo`，cwd = `repo/a/b`：

- `git_root` → `repo`
- `project_files` → `[repo/AGENTS.md, repo/a/CLAUDE.md, repo/a/b/AGENTS.md]`（root 先，同目录 AGENTS.md 优先）
- `skill_dirs` → `[<HOME>/skills, repo/.agents/skills, repo/.freehand/skills, repo/a/b/.agents/skills, repo/a/b/.freehand/skills]`

### A.5 JSON 编码档

下面是 **Python `repr` 的输出**（反斜杠被 repr 二次转义：`"bs": "\\\\"` 表示 JSON 字节里实际是
`"bs": "\\"`，即字符串内容一个反斜杠）。`ascii=False` 行的 `"ls"`/`"nbsp"` 在 repr 里显示成不可见字符，
它们分别是 U+2028 与 U+00A0 **原样输出**：

```text
ascii=True  : "e": "\ud83d\ude00", "ls": "\u2028", "nbsp": "\u00a0", "tab": "\t",
              "slash": "/", "q": "\"", "bs": "\\\\", "del": "\u007f", "ctl": "\u0001"
ascii=False : "e": "😀", "ls": "<U+2028 原样>", "nbsp": "<U+00A0 原样>", "tab": "\t",
              "slash": "/", "del": "<U+007F 原样>", "ctl": "\u0001"
```

读数要点：
- **增补平面**：A 档输出 UTF-16 代理对 `\ud83d\ude00`（两个 `\uXXXX`），不是 `\U0001f600`。
- `U+007F`（DEL）在 A 档被转义、在 B 档原样；`U+0001` **两档都转义**。
- `/` 两档都不转义；`"`→`\"`、`\`→`\\`。

`indent=1` 的空容器：`{"a": [], "b": {}}` → `"a": []`、`"b": {}`（不换行）；
嵌套 `{"c":[1,{"d":null}]}` → 元素 2 空格、内层键 3 空格、`]` 回 1 空格。

### A.6 `first_user_text`（0.1.1 历史）

0.1.1 版本曾对空正文抛 `IndexError`；0.1.4 已有 `if text else ""` 保护，本附录不再适用。
保留此标题只为解释台账 #39 的来源，当前实现与测试**不要**复刻该崩溃。

### A.7 OAuth 端到端（假服务器 + 假浏览器）

- `login(port=0)` 成功：`first=true`、`subject="sub-1"`、`client_id="issued-client-42"`（来自回调 query）。
- 回调 200 body 逐字：
  `<!doctype html><meta charset=utf-8><title>Freehand</title><body style='font-family:system-ui;padding:3em'><p>Signed in. You can close this window and return to the terminal.</p></body>`
- 授权 URL 参数顺序与内容（实测）：
  `client_id=dynamic_agent_client&response_type=code&redirect_uri=http%3A%2F%2F127.0.0.1%3A56082%2Fauth%2Fcallback&scope=openid+profile+email+offline_access+resource.invoke+chatgpt.tokens.use.direct&resource=https%3A%2F%2Fapi.openai.com%2Fv1&state=…&nonce=…&code_challenge=…&code_challenge_method=S256&ext_agent_host_id=urn%3Auuid%3A…&agent_name_hint=Freehand`
- code exchange 表单字段：`client_id, code, code_verifier, grant_type, redirect_uri, resource`。
- `acct` 键：`access_token, client_id, email, expires_at, ext_agent_host_id, id_token, issuer,
  plan_usage, refresh_token, saved_at, scopes, subject, token_type`。
- **`auth.json` 权限：Windows 上 `0o666`**。
- 快路径：0 次请求。边界 `expires_at-300 == now`：1 次请求，refresh_token 轮换。
- 双检（`force_refresh` + fresh + token 已变）：0 次请求，返回对方的 token。
- `invalid_grant` → `NeedLogin("the ChatGPT sign-in is no longer valid (invalid_grant); run \`freehand login\`")`。
- `_clear_tokens` 后保留：`client_id, email, ext_agent_host_id, issuer, plan_usage, saved_at, scopes,
  subject, token_type`。
- `host_id`：`urn:uuid:4af6ba8b-…`，两次调用相同。
- 损坏 `auth.json`：`load()` 抛 `JSONDecodeError`；`api_keys()` 返回 `{}`。
- `auth.json` 内容为 **A 档**（`"email": "\u4e2d\u6587@\u4f8b.com"`）。
- `error_code` 七组结果见 §3.7。

### A.8 压缩

- T-P1 样本 `keep_tokens=1` → `cut=7`、`history=[0,1,2,3,4,5]`、`prefix=[6]`、`kept=[7,8,9]`。
- 截掉最后一条 output → `prepare` 返回 `None`。
- 首条为 `PREFIX+"OLD SUMMARY"+SUFFIX` → `cut=7`、`previous="OLD SUMMARY"`、`history` 从 index 1 开始。
- 半包裹 → `start=0`、`previous=""`、首条留在 `history`。
- `serialize` 结果：
  `'[User]: task A\n\n[Assistant]: done 1\n\n[Assistant tool call]: bash({})\n\n[Tool result]: ok\n\n[User]: [harness] note\n\n[User]: task B\n\n[Assistant]: reply B\n\n[Assistant tool call]: bash({})\n\n[Tool result]: ok'`
- `prompt(U("hi"), previous="", split=False)` 尾部为 `FORMAT` 原文；
  `previous="OLD", split=True` 会插入 `<previous-summary>\nOLD\n</previous-summary>\n\n`。
- 常量长度：`PREFIX` 96 / `SUFFIX` 11 / `SYSTEM` 205 / `FORMAT` 611 / `SPLIT_FORMAT` 259（均 ASCII，字符=字节）。
- 2000 截断：`"x"*2500` → 尾部 `…\n[... 500 more characters truncated]`。
- `threshold({"context_window": True}, DEFAULTS) == 1`；`{"context_window": 1000000.0} → None`。
- `estimate`: `"abcd"→1`、`"abcde"→2`、`[{"type":"input_image"}]→1200`、`True/False/None→0`、
  `{"id":"x"*100}→0`。
- `validate({"threshold_tokens": True})` → `ValueError: compaction.threshold_tokens must be a positive safe integer`。

---

## 附录 B：行号索引

| 主题 | 位置 |
|---|---|
| `HOME` / `auth_base` | auth.py:56-61 |
| `b64url` / `jwt_claims` / `error_code` | auth.py:64-86 |
| `post_form` / `get_json` | auth.py:89-102 |
| `Store.load/_write_private/save/host_id` | auth.py:113-147 |
| `Store.active/has_login/api_keys/set_api_key/_locked` | auth.py:149-192 |
| `access_token`（刷新与双检） | auth.py:194-225 |
| `_clear_tokens` / `_apply_token_response` | auth.py:228-243 |
| `_Callback`（HTTP 服务） | auth.py:247-304 |
| `check_id_token` | auth.py:307-322 |
| `login` | auth.py:325-387 |
| `logout` | auth.py:390-413 |
| `list_models` | auth.py:416-423 |
| `DEFAULTS`/`PREFIX`/`SUFFIX`/`SYSTEM`/`FORMAT`/`SPLIT_FORMAT` | compaction.py:8-29 |
| `SummaryRequest` | compaction.py:32-51 |
| `validate` / `settings` / `threshold` | compaction.py:54-99 |
| `text` / `estimate` / `fingerprint` | compaction.py:102-127 |
| `usage_checkpoint` / `context_tokens` | compaction.py:130-143 |
| `calls_and_results` / `user_start` / `prepare` | compaction.py:146-202 |
| `serialize` / `prompt` / `overflow` | compaction.py:205-255 |
| `PROMPT`/`DISPLAY_NOTE`/`INTERACTIVE_NOTE` | session.py:27-42 |
| `USER_SETTINGS`/`PROVIDER_SETTINGS`/`PROJECT_FILES` | session.py:43-51 |
| `SERVICES` / `CONTEXT_WINDOWS` | session.py:54-110 |
| `sessions_dir` / `settings_path` | session.py:114-123 |
| `read_settings` / `load_settings` | session.py:126-158 |
| `gateway` / `gateway_route` | session.py:161-181 |
| `_settings_lock` / `_atomic_write_json` / `write_settings` | session.py:184-208 |
| `CONNECTION_SETTINGS` / `sync_connection` / `model_changes` | session.py:211-234 |
| `save_setting` / `save_session_setting` | session.py:237-260 |
| `models_cache` / `refresh_models` / `sync_catalog` / `models_stale` / `context_window` | session.py:300-392 |
| `new_config` | session.py:533-568 |
| `create` | session.py:573-601 |
| `project_path` / `info` / `first_user_text` / `clip_title` | session.py:464-518 |
| `all_sessions` / `find` | session.py:521-535 |
| `fork` | session.py:695-747 |
| `trash` / `set_title` | session.py:593-619 |
| `GIT` / `git_root` / `project_key` / `trust` / `set_trust` | session.py:764-795 |
| `project_files` / `environment` / `user_file` | session.py:798-827 |
| `front_matter` / `skill_dirs` / `skills` | session.py:830-875 |
| `context_block` / `own_command` | session.py:878-912 |
| `IMAGE_RE` / `existing` / `find_images` / `image_path` | inputs.py:29-44、162-180、218-226 |
| `FileIndex` / `ProjectHistory` / `InputCompleter` | inputs.py:47-159 |
| `run_shell` / `shown_so_far` / `stop_shell` | inputs.py:229-270 |
| `write_json`（W2） | agent.py:336-341 |
| `image_mime` / `image_part` | agent.py:353-376 |
| `truncate_middle` | agent.py:553-560 |
| `journal` / `load_config` | agent.py:880-903 |
| `save_transcript` / `load_transcript_if_edited` / `sync` / `save_meta` / `load_state` | agent.py:988-1081 |
| `compact_context` | agent.py:1378-1469 |
| `_session_lock` / `SessionBusy` | agent.py:1558-1572、676 |
