# server.py / control.py → axum 实现手册

配套规格：[docs/03-interfaces-server.md](../docs/03-interfaces-server.md)（下称「规格」）。本文**不复述契约**，只回答两件事：**代码怎么组织**、**怎么证明做对了**。

行号一律指原始 Python 源：`E:\Agent\FreeHand\src\freehand\{server.py,control.py,web/index.html}`。凡本文与规格冲突处，以源码为准并在此标注。

---

## 0. 对账口径（先统一，否则 57 这个数字对不上）

| 项 | 口径 | 出处 |
|---|---|---|
| 57 = 30 GET + 27 POST | GET 侧 `G0`…`G28` 加 `G29=/api/ticket` 共 30 个编号，**静态一律算 1 条**（G1），`404` 兜底算 1 条（G28）；POST 侧 `P1`…`P27`（含 0.1.4 `put-back`） | server.py:840-1046 / 1093-1240 |
| POST 侧 `P1`…`P26` | 26 个编号，`P26` = `404` 兜底 | server.py:980-1126 |
| 环形缓冲 | **500 条**，不是 509 | control.py:226 |
| 心跳 | **15.0 秒** | server.py:64 `PING_S` |
| 代码规模锚点 | server.py 1289 行、control.py 1134 行、index.html 144 行（本文全部逐行读过） | — |

> 计数口径必须写进测试常量，否则「57 条全绿」这句话没有意义：静态少一个文件、404 兜底漏一条，都会让分母漂移。

---

## 1. 实现蓝图

### 1.1 crate 与模块落点

```
crates/freehand-server/
  src/
    lib.rs          pub fn router(state) -> Router；pub use hub::{Hub, Controller};
    hub.rs          Hub（token/cwd/controllers/signin/active/build/on_shutdown）  ← server.py:216-644
    control.rs      Controller（emit/buffer/seq/state/send/turn/...）            ← control.py:196-1098
    http/
      mod.rs        Router 组装 + 中间件顺序
      auth.rs       AllowedGet / AllowedPost 两个 extractor                     ← server.py:671-687
      reply.rs      reply()/json()/双 Cache-Control/错误壳                       ← server.py:647-763
      body.rs       JsonBody extractor（Content-Length 语义）                    ← server.py:707-723
      routes_get.rs 30 个 GET handler                                           ← server.py:765-918
      routes_post.rs 27 个 POST handler                                         ← server.py:980-1126
    static.rs       启动快照 + themed()                                         ← server.py:42-58, 741-751
    sse.rs          EventLog（seq+500 环+listeners）与 events()                 ← server.py:920-958
    fallback.rs     静态命中的 GET 兜底 + 404 JSON                              ← server.py:741-751, 917-918
  web/              上游 web/ 原样拷贝（见 §5.3）
```

与 `docs/05-plan.md` M6 的 `http.rs / control.rs / static.rs / sse.rs` 对得上，只多出子目录拆分。

**`control.rs` 必须是 `hub.rs` 的兄弟而不是 `http/` 的子模块**：`Controller` 不依赖 HTTP，SSE 只依赖它的 `subscribe()`。

### 1.2 三个核心类型

```text
ServerConfig { ping: Duration /*默认 15s*/, watch_every: Duration /*0.5s*/,
               tail_every: Duration /*0.2s*/, body_max: usize /*64_000_000*/,
               image_max: usize /*4_000_000*/, web_dir: Option<PathBuf> }
```

`PING_S` 等在 Python 里是模块常量（server.py:64-67），在 Rust 里**必须是可注入的配置**，否则 §5.2 的 ping 测试只能等 15 秒。默认值逐字对齐常量，测试注入 50ms。

```text
Hub {
  cwd: PathBuf, token: String,          // secrets.token_urlsafe(24) → 32 字符 base64url
  controllers: Mutex<HashMap<String, Arc<Controller>>>,   // 见 §4.1
  signin: Mutex<SigninState>, build: String,
  active: AtomicU64,                     // 每个请求开头刷新（server.py:727, 961）
  workbench: Arc<Workbench>, on_shutdown: Option<ShutdownHook>,
}
Controller {
  dir: PathBuf, cwd: PathBuf, agent: Arc<Agent>,
  inner: Mutex<Inner>,       // seq / buffer / listeners / busy / stopping / queued / waiting / deferred / pending
  ...                       // 与 control.py:196-243 一一对应
}
Inner { seq: u64, buffer: VecDeque<Value> /*cap 500*/, listeners: Vec<mpsc::UnboundedSender<Value>>,
        busy: bool, stopping: bool, queued: Vec<String>, waiting: Vec<Value>, deferred: ..., pending: Map }
```

**`token` 的字节口径**：`secrets.token_urlsafe(24)` = 24 随机字节 → base64url 无填充 → **恰好 32 个字符**，字符集 `[A-Za-z0-9_-]`。Rust 用 `base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(rand::random::<[u8;24]>())`。不要用 `uuid`、不要 hex（长度会变，desktop 的 token 校验只看非空，但测试与日志对账会不同）。取 `rand` 时避免引入不必要特性。

### 1.3 路由表怎么组织（关键：**不要**写一条大 if 链，但必须复刻其优先级）

Python 的优先级在 `get()` 的 if/elif 顺序里（server.py:765-918）：`bootstrap.js` → `workbench/{action}`(3段) → `sessions/{sid}/pdf`(4段) → `ping` → `state` → `models` → `model-icons/{x}.svg` → `archived` → `commands` → `settings` → `search` → `files` → `mcp/{n}/tools`(4段) → `sessions/{sid}`(3段) → `images|queued-images`(5段) → `file` → `file-info|file-preview|download` → `changes` → `rewind-preview` → `context` → `export` → `models` → `events` → 404。

Rust 侧**不需要**按这个顺序排 router —— `matchit` 的匹配规则（静态段优先于参数段、段数不同即不同路由）已经保证同样的结果，而且 Python 里真正可能「互吞」的只有一处：3 段的 `sessions/{sid}` 与 4 段的子路径，段数不同天然分开（规格 4.1 末尾注也点了这一点）。真正需要显式处理的是下面 5 类：

| # | 坑 | 处理 |
|---|---|---|
| R1 | `model-icons/{name}.svg`：**axum 的参数段不能带后缀**（`{name}.svg` 不合法/不按后缀匹配） | 注册 `/{name}`，在 handler 里 `strip_suffix(".svg")`，失败即 404（server.py:800-801 的 `parts[2].endswith(".svg")` 与 `parts[2][:-4]`） |
| R2 | `/api/workbench/bootstrap.js` 与 `/api/workbench/{action}` 静态段 vs 参数段 | matchit 静态优先，可共存；**测试必须显式断言** bootstrap.js 命中 G2 而非 G3（否则前端拿不到 `window.freehandSavedState`） |
| R3 | 尾斜杠与空段：Python 用 `[p for p in path.split("/") if p]`（server.py:767、968），所以 `/api/ping/`、`//api//ping` 都等价 | 挂 `NormalizePathLayer::trim_trailing_slash()`（tower-http），并在测试里断言 `/api/ping/` 与 `/api/ping` 同结果 |
| R4 | 静态资源是**单段任意路径**（24 个文件 + `/`），且必须让 `POST /anything` 得到 404（不是 405） | 不要 `route("/{name}", get(...))`（那会让 POST 变 405）。统一走 **fallback handler**（见下） |
| R5 | `GET /index.html` 必须 404（不在 STATIC 表），`GET /` 必须命中 | fallback 里查表；表键是 `"/"` 与 `"/" + name`，`index.html` 只映射到 `"/"`（server.py:47） |

Router 骨架（顺序即书写顺序，但语义由上表保证）：

```text
Router::new()
  .route("/api/workbench/{action}", get(g_workbench).post(p_workbench))
  .route("/api/workbench/bootstrap.js", get(g_bootstrap))        // R2
  .route("/api/ping", get(g_ping))
  .route("/api/state", get(g_state))
  .route("/api/models", get(g_models))
  .route("/api/model-icons/{name}", get(g_model_icon))           // R1
  .route("/api/archived", get(g_archived))
  .route("/api/commands", get(g_commands))
  .route("/api/settings", get(g_settings).post(p_settings))
  .route("/api/search", get(g_search))
  .route("/api/files", get(g_files))
  .route("/api/mcp/{name}/tools", get(g_mcp_tools))
  .route("/api/sessions/{sid}", get(g_session))
  .route("/api/sessions/{sid}/pdf", get(g_pdf))
  .route("/api/sessions/{sid}/events", get(g_events))
  .route("/api/sessions/{sid}/images/{file}", get(g_image))
  .route("/api/sessions/{sid}/queued-images/{file}", get(g_queued_image))
  .route("/api/sessions/{sid}/file", get(g_file))
  .route("/api/sessions/{sid}/file-info", get(g_file_info))
  .route("/api/sessions/{sid}/file-preview", get(g_file_preview))
  .route("/api/sessions/{sid}/download", get(g_download))
  .route("/api/sessions/{sid}/changes", get(g_changes))
  .route("/api/sessions/{sid}/rewind-preview", get(g_rewind_preview))
  .route("/api/sessions/{sid}/context", get(g_context))
  .route("/api/sessions/{sid}/export", get(g_export))
  .route("/api/sessions/{sid}/models", get(g_session_models))
  .route("/api/sessions/{sid}/file-action", post(p_file_action))
  .route("/api/sessions/{sid}/message", post(p_message))
  .route("/api/sessions/{sid}/shell", post(p_shell))
  .route("/api/sessions/{sid}/revert-files", post(p_revert_files))
  .route("/api/sessions/{sid}/undo", post(p_undo))
  .route("/api/sessions/{sid}/rewind", post(p_rewind))
  .route("/api/sessions/{sid}/flag", post(p_flag))
  .route("/api/sessions/{sid}/branch", post(p_branch))
  .route("/api/sessions/{sid}/delete", post(p_delete))
  .route("/api/sessions/{sid}/interrupt", post(p_interrupt))
  .route("/api/sessions/{sid}/unqueue", post(p_unqueue))
  .route("/api/sessions/{sid}/suggestion", post(p_suggestion))
  .route("/api/sessions/{sid}/config", post(p_config))
  .route("/api/sessions/{sid}/title", post(p_title))
  .route("/api/sessions", post(p_sessions))
  .route("/api/projects", post(p_projects))
  .route("/api/trust", post(p_trust))
  .route("/api/shutdown", post(p_shutdown))
  .route("/api/login", post(p_login))
  .route("/api/provider", post(p_provider))
  .route("/api/logout", post(p_logout))
  .route("/api/mcp", post(p_mcp))
  .route("/api/model-icons", post(p_model_icons))
  .fallback(fallback)           // R4/R5：GET 静态命中 → 200；其余一律 404 JSON
```

`fallback` 的语义必须精确复刻 `do_GET` 的头部（server.py:840-861）+ 末尾 `raise ApiError(404,"Not found.")`（918）：

1. `path == "/"` 且 query **含** `token` → 查 §3.4 的 token 200 分支（**在鉴权之前**）；
2. 未通过鉴权 → 403 文本（§3.3）；
3. `path` 在 STATIC → 200 + MIME + CSP，`/` 额外 `themed()`；
4. 否则 → 404 JSON。
   对非 GET 方法（`method != GET`）直接跳 4，得到 404 而非 405 —— 与 `do_POST` 的 404 一致（server.py:1126）。

> 405 只应出现在「路径已注册但方法不对」时（如 `DELETE /api/ping`）。源码对 `PUT/DELETE/HEAD` 一律 501（规格 §1 末）。这两种都不是前端会走的路，选 405 即可，但要在差异表里记一笔。

### 1.4 请求处理管线的顺序（最容易搞反的地方）

Python 的每个请求实际顺序是：

```
do_GET/do_POST
  ├─ hub.active = now()                              server.py:727 / 961
  ├─ GET: 解析 query（首值）                          :728-729
  ├─ GET 且 path=="/" 且 query 有 token → 200 页面       :730-736   ← 在鉴权之前！
  ├─ allowed(changing=False/True)                    :737-740 / 962-966
  ├─ GET: STATIC 命中 → 200（+ CSP、+ themed）        :741-751
  ├─ 业务分派 get()/post()                           :753, 968
  └─ 异常映射 → JSON                                 :752-763 / 967-978
```

Rust 的等价物用 **extractor** 表达，顺序由 handler 签名从左到右保证：

```text
async fn p_message(AllowedPost /*1*/, Path(sid) /*2*/, JsonBody /*3*/, State(hub)) -> Result<Json>
async fn g_ping   (AllowedGet  /*1*/, State(hub)) -> Result<Json>
async fn root      (/* 不取 Allowed* */ Query, State) -> Response   // token 200 分支自己判 Host+token
```

要点：

- **`Allowed*` 必须是第一个参数**。源码在鉴权失败时**不读 body**（963-964 注释明说「the body is not read: the connection cannot carry another request」），extractor 顺序保证 `JsonBody` 不会先被执行。
- `GET /`（token 引导）**不取 `AllowedGet`**，否则 `GET /?token=T` 会先被 403 拦截，引导流程直接死掉。
- `allow` 里需要 `changing: bool` 区分，所以拆成两个类型而不是一个带参 extractor —— 两个类型的 rejection 响应体不同（§3.3）。

### 1.5 SSE：用 `axum::response::sse`，但状态机必须照抄 control.py

#### 1.5.1 为什么不能用 `tokio::sync::broadcast`

这是本节最重要的一句话：**broadcast 在语义上就是错的，不是「性能略差」**。

1. **会丢消息。** `broadcast` 的每个 receiver 有容量上限，落后超过 `capacity` 就返回 `RecvError::Lagged` 并**丢弃最旧的消息**。本服务的硬契约是「连接建立后，hello 之后的每条事件都必须按 seq 连续到达」——前端 `app.js:3332-3362` 靠 `resumed` + `id:` 判断要不要整页重载，丢一条就断链。`Lagged` 不是「慢一点」，是「静默丢事件」。
2. **补发与订阅无法原子。** broadcast 只能给你「从现在开始」的接收端，没有「从 seq X 开始并衔接」。要补发就得先 `replay_after` 再 `subscribe`，两步之间 emit 的事件会**永久丢失**；反过来先 `subscribe` 再 `replay_after` 会**重复**投递（前端会画出两条同样的消息）。Python 用一把锁把两者夹在一起（server.py:923-926），broadcast 没有任何 API 能表达这一点。
3. **容量语义不同。** 500 条环形缓冲是**补发窗口**，不是 receiver 队列上限；每条连接的实际待发量取决于客户端读多快。用 broadcast 会把两件事混成一个容量参数。

正确结构：**共享一份 `EventLog`（seq + 500 环），每个连接一个 `mpsc::UnboundedSender`**。

```text
// control.rs 内，和 Python 的 self.buffer/self.seq/self.listeners 一一对应
Inner {
  seq: u64,
  buffer: VecDeque<Value>,                 // cap 500，emit 时 push_back + 超限 pop_front
  listeners: Vec<UnboundedSender<Value>>,  // 每个 EventSource 一个
}

fn emit(&self, mut ev: Value) {
    let (senders, snapshot_state) = {
        let mut inner = self.inner.lock();          // 一把锁
        inner.seq += 1;
        ev["seq"] = json!(inner.seq);
        inner.buffer.push_back(ev.clone());
        if inner.buffer.len() > 500 { inner.buffer.pop_front(); }
        (inner.listeners.clone(), ())               // 锁内拷一份
    };                                              // ← 出锁
    for tx in senders { let _ = tx.send(ev.clone()); }   // 锁外发；send 失败=连接已断，忽略
}
```

逐条对齐 control.py:246-276：

| Python | 行 | Rust |
|---|---|---|
| `with self.lock:` 内 `seq += 1` | 268 | 锁内自增 |
| `{**event, "seq": self.seq}` | 269 | `ev["seq"] = seq`（seq 字段写在最后，JSON 键顺序会变——**不影响**，前端按字段名取） |
| `self.buffer.append(event)`（`deque(maxlen=500)`） | 226, 270 | `push_back` + 手动 `pop_front`（`VecDeque` 没有 maxlen） |
| `listeners = list(self.listeners)` | 271 | `listeners.clone()` |
| `for listener in listeners: try: listener(event) except: pass` | 272-276 | `for tx in senders { let _ = tx.send(..) }`（`send` 返回 `Err` 即断线，等同 `except: pass`） |
| `turn_end` 时写 `workbench.json` 标记 | 247-255 | 同一处，注意**失败不能让 turn 失败**（`if let Err(_) = ..` 吞掉） |

> 注意 `emit` 里对 `retry` / `doing` / `transport_notice` 的更新也在锁内（256-267）。这些字段喂给 `state()`，`state()` 自己也拿同一把锁（289-294）——Rust 用同一把 `Mutex<Inner>` 即可，别拆两把，否则 `state()` 会读到半更新。

#### 1.5.2 首帧 hello 与补发：注册 + 取 missed 必须同一把锁

Python（server.py:920-937）：

```python
inbox = queue.Queue()
with c.lock:                                   # ← 同一把锁
    missed = c.replay_after(after) if after is not None else None
    c.listeners.append(inbox.put)
    hello_seq = c.seq
try:
    ... 发 hello(resumed = missed is not None, seq = hello_seq) ... 然后发 missed ...
```

Rust 必须写成：

```text
fn subscribe(&self, after: Option<u64>) -> (u64, Option<Vec<Value>>, UnboundedReceiver<Value>) {
    let (tx, rx) = mpsc::unbounded_channel();
    let mut inner = self.inner.lock();      // ← 与 emit 同一把锁
    let missed = after.map(|s| Self::replay_after(&inner, s));   // 读 buffer
    inner.listeners.push(tx);               // 注册
    let hello_seq = inner.seq;              // 读 seq
    drop(inner);
    (hello_seq, missed, rx)
}
```

这样三件事在同一个临界区内完成，**中间不可能插入一次 `emit`**。任何「先 `replay_after` 再 `subscribe`」的写法都能通过单连接冒烟测试，却会在 §5.2 的并发压测里丢事件 —— 这正是规格 §12① 点名的失败模式。

`replay_after` 的边界（control.py:278-287）逐条照抄，**不要「顺手简化」**：

| 条件 | 返回 | resumed |
|---|---|---|
| `after == None` | 不调用 | `false` |
| `last_seq < 0` | `None` | `false` |
| `last_seq > self.seq` | `None`（客户端来自「未来」，例如服务重启后 seq 归零） | `false` |
| `last_seq == self.seq` | `Some(vec![])` | **`true`**（无事件可补，但连接有效） |
| `buffer` 空 或 `buffer[0].seq > last_seq + 1` | `None`（缺口太老） | `false` |
| 否则 | `buffer` 中 `seq > last_seq` 的 | `true` |

`last_seq > self.seq` 这条在 Rust 里容易漏：`u64` 上要显式判 `s > seq`，别用 `saturating_sub` 绕过去。

#### 1.5.3 帧格式与心跳（逐字节）

源码（server.py:946-951）：

```
有 seq:  "id: {seq}\n" + "data: {json}\n\n"
无 seq:  "data: {json}\n\n"
空闲:    ": ping\n\n"
```

axum 侧：

```text
Event::default().id(seq.to_string()).data(json_string)   // 有 seq
Event::default().data(json_string)                        // 无 seq（本服务实际不产生，hello 也有 seq）
```

`Sse::new(stream)` 会自动补末尾 `\n\n`。**JSON 必须单行**：`serde_json::to_string`（不是 `to_string_pretty`）；Python 用 `ensure_ascii=False`（948），serde_json 默认不转义非 ASCII，一致。

心跳有两条路，**推荐 A**：

- **A. `KeepAlive`**：`Sse::new(stream).keep_alive(KeepAlive::new().interval(cfg.ping).text("ping"))`。
  - 生成的字节是 `: ping\n\n`（`Event::comment("ping")`），与 `server.py:950` 完全一致。
  - **必须显式 `.text("ping")`**：不设 text 时 axum 发的是 `: \n\n`，字节不同。这是最容易漏的一行。
  - 语义与源码的 `inbox.get(timeout=15)` 近似：都是「空闲 15s 才发」，有事件时不发。
- **B. 自己 merge**：`tokio::time::interval` + `select!`，把 ping 作为流里的一个 item 手动产出。好处是计时起点完全可控（源码是「每 15s 无事件」，不是「距上次写 15s」）。若 §5.2 的心跳断言对时序敏感，用 B。

响应头（server.py:928-933）：源码**不发** `Content-Length` 且发 `Connection: close` 并置 `close_connection=True` —— 即**每条 SSE 连接只服务一个请求，之后关闭**。axum 的 `Sse` 是 chunked 无限流，天然无 `Content-Length`；`Connection: close` 需要用 `Response::builder().header(CONNECTION, "close")` 包一层：

```text
let resp = Sse::new(stream).keep_alive(...).into_response();
(resp.headers_mut().insert(CONNECTION, HeaderValue::from_static("close")), resp)
```
（`Sse::into_response` 已经设好 `content-type: text/event-stream`、`cache-control: no-store`；`charset=utf-8` 需要自己 append，源码是 `text/event-stream; charset=utf-8`，axum 默认可能只给 `text/event-stream`。**断言完整头值**。）

#### 1.5.4 连接生命周期

- 出锁后构造流：`stream::iter(pending_events).chain(UnboundedReceiverStream::new(rx))`，其中 `pending_events = [hello].chain(missed.unwrap_or_default())`，顺序是 **hello 在前、补发在后**（server.py:934-937）。
- `hello` 的 `state` 取 `c.state()`（935）—— 注意它在锁**外**调用；`state()` 自己再拿锁。Rust 同理，不要在 `subscribe` 的临界区里调 `state()`（会自锁死，除非用可重入锁；Python 用的是 `RLock`（control.py:208），Rust 的 `Mutex` 不可重入 —— **这是从 Python 直译时必炸的一处**）。
- 断线清理：drop 时从 `listeners` 移除。不要在 `Drop` 里盲删（要按 sender 身份移除）。实用做法：给每个连接一个 `u64 conn_id`，`listeners: Vec<(u64, UnboundedSender)>`，`subscribe` 返回 `conn_id`，用一个 `ConnectionGuard` 持有 `(Arc<Controller>, conn_id)`、`impl Drop` 时加锁 `retain(|(id,_)| id != conn_id)`（对应 server.py:955-958 的 `finally`）。
- 写失败：`mpsc` 的 receiver 侧在客户端断开后 `send` 会失败，但 receiver 本身仍存在直到流被 drop。`Sse` 流被 hyper drop 后 guard 触发清理。并发压测（§5.2）要断言 listeners 数量回落，否则长时间运行会泄漏。

### 1.6 响应封装：`reply()` 的三个必须复刻的行为

```text
fn reply(status, body: Bytes, ctype: &str, extra: &[(HeaderName, HeaderValue)], close: bool) -> Response
```

对齐 server.py:690-702，顺序即头的顺序（用 `headers.append` 而非 `insert`）：

1. `Content-Type: <ctype>`
2. `Content-Length: <len>`（axum `Body::from(Bytes)` 会自动给；但 SSE 需要小心——SSE 无 `Content-Length`）
3. `Cache-Control: no-store`
4. `X-Content-Type-Options: nosniff`
5. `Referrer-Policy: no-referrer`
6. `Connection: close`（**仅当** `close`）
7. 逐个 `extra`

**双 `Cache-Control` 必须用 `append`。** `reply()` 无条件先 `send_header("Cache-Control","no-store")`，随后 `for k,v in headers.items(): self.send_header(k,v)` —— `send_header` 是追加不是覆盖，HTTP 层真的出现两个同名头。Rust 的 `HeaderMap::insert` 会覆盖，**只有 `append` 能还原**。已知三处重复（规格 3.2 只点了两处，第三处是我在源码里核出的）：

| 路由 | 第二个值 | 行 |
|---|---|---|
| `GET /api/model-icons/{name}.svg` | `max-age=604800` | server.py:805 |
| `GET /api/sessions/{sid}/images/{file}`、`/queued-images/{file}` | `private, max-age=86400` | server.py:847 |
| `GET /api/sessions/{sid}/file` | `no-store`（**重复两次 no-store**） | server.py:850 |

测试用 `resp.headers().get_all(CACHE_CONTROL).iter().count()` 断言（reqwest/hyper 的 `get` 只返回第一个，`insert` 写法会被这个断言抓住）。

**`Server` 头**：规格 §1 写 `server_version = "freehand"`（656），但实际发出的头是 `Server: freehand <sys_version>`（`BaseHTTPRequestHandler.version_string()` 拼接 `server_version + " " + sys_version`，默认 sys_version 形如 `Python/3.13.x`）。Rust 侧发 `Server: freehand` 或干脆不发，**登记为差异**，不要试图复刻 Python 版本号。前端与 desktop 都不读它。`Date` 头同理（Python 自动发、axum 不发）。

**JSON 序列化**：全部 `serde_json::to_vec`（紧凑、不转义非 ASCII）→ `application/json; charset=utf-8`（705）。唯一例外是 bootstrap.js（§2.4）。

---

## 2. 静态资源

### 2.1 快照的读盘时机

源码是 **模块 import 时**读一次（server.py:42-48），即「进程启动时」。语义承诺写在注释里（45-46）：*「the page a server hands out is the one it was started with, so an update on disk does not pair a new page with the old API until the server restarts」*——**不把新页面配旧 API**。

Rust 的三种落法，按推荐度：

| 方案 | 读盘时机 | 优点 | 缺点 |
|---|---|---|---|
| **A. 启动时 `fs::read_dir`（推荐）** | `main`/`router()` 构建期，`web_dir`（默认 `<exe 同级>/web`，或 `FREEHAND_WEB_DIR` 覆盖） | 与源码 1:1；「改盘上文件不生效、重启生效」可自动化验证；desktop 的 404-补文件逻辑也成立 | 打包时必须把 `web/` 作为资源拷到 exe 旁（Tauri sidecar 要多带一个目录） |
| B. `include_bytes!` / `include_dir!` | 编译期 | 单文件分发、零缺失 | 严格说不是「启动时读盘」；二进制里的页面与磁盘 `web/` 可以长期不同步，而 desktop 会一直看到「服务端永远不 404」，`development.js:24-25` 的补文件机制失效 |
| C. `ServeDir` | 每请求 | 少写代码 | **禁止**，见 §6② |

选 A；`ServerConfig.web_dir` 就是为测试与打包留的注入口。构建 `STATIC` 的规则逐条对齐 server.py:43-48：

```text
TYPES = { ".html": "text/html; charset=utf-8", ".js": "text/javascript; charset=utf-8",
          ".css": "text/css; charset=utf-8",       ".svg": "image/svg+xml" }
STATIC: HashMap<String, (Bytes, &'static str)> =
    for p in sorted(read_dir(web_dir)):                 // 只扫顶层，不递归
        if p.is_file() && TYPES.contains(p.extension()):  // 后缀白名单 4 种，大小写敏感
            key = "/" + (if p.file_name == "index.html" { "" } else { p.file_name })
            STATIC.insert(key, (read(p), TYPES[p.ext]))
```

必须复刻的 6 个细节：

1. **只扫顶层**（`iterdir`，不是 `rglob`）。web/ 目前是平铺的；子目录里的东西不对外。
2. **后缀白名单恰好 4 个**。所以 `web/file-icons.LICENSE`、`web/model-icons.LICENSE` **不对外**（包在 404 里）。Rust 用 `extension()` 比对字符串，不要把 `LICENSE` 当后缀（`Path::extension()` 对 `file-icons.LICENSE` 返回 `Some("LICENSE")`，不在白名单 → 正确排除）。
3. **大小写敏感**：Python `p.suffix` 保留原样，`APP.JS` 不匹配 `.js`。Rust `extension()` 同理，别 `to_lowercase()`。
4. **`index.html` 映射为 `"/"`**；`/index.html` **不在表里**。
5. **可服务项恰好 24**（`index.html` + 23 个其他文件）。测试断言 `len(STATIC) == 24`，否则前端白屏。
6. 读失败（文件被占用/权限）**不能让服务起不来**：源码在 import 期直接抛，进程退出。Rust 侧建议同样 `expect` 并给出清晰错误——静默跳过会让前端缺文件后白屏且难查。

### 2.2 `/` 的主题注入（desktop 的硬依赖）

```text
fn themed(page: Bytes) -> Bytes {
    let theme = load_settings().get("web_theme").as_str()   // 读不出来就 "dark"
        .filter(|t| *t == "light" || *t == "dark").unwrap_or("dark");
    // 只有恰好 light/dark 才替换；"system"/None/其它 → 原样返回
    page.replace_once(b"<html lang=\"en\">", format!(r#"<html lang="en" data-theme="{theme}">"#).as_bytes())
}
```

- 替换 **1 次**（Python `replace(..., 1)`，58）。`index.html:2` 正是 `<html lang="en">`，字节精确（无尾随空格）。
- 触发条件：`settings.web_theme ∈ {"light","dark"}`；否则原样（56-57）。注意 `"system"` 是合法设置值（server.py:74）但**不注入**。
- 读设置失败 → `dark`（52-55）。**每次 `GET /` 都调**（743-744），不是启动时缓存——因为 `POST /api/settings` 能在运行中改它。Rust 里这是同步 IO，放在 async handler 要用 `tokio::task::spawn_blocking` 或读缓存（缓存需要失效钩子，容易引入不一致，**推荐 `spawn_blocking`**）。
- 配合 `POST /api/settings` 改 `web_theme` 后刷新页面应立刻生效——这是可测的行为断言。

### 2.3 无 SPA 回退

未知路径 → **404 JSON** `{"error":"Not found.","code":"error"}`（918）。不要 `fallback_service(ServeFile(index.html))`。

原因不只是「前端不用」：`desktop/development.js:24-25` 把**静态文件 404** 当作「服务端比磁盘旧」的信号去补文件。若 Rust 对 `/anything` 返回 index.html，desktop 会以为「服务端有这个文件」，永远不补，且用户手输错路径时看到首页而非 404。规格 3.4 已写。

### 2.4 `GET /api/workbench/bootstrap.js`（唯一的 `ensure_ascii=True`）

源码（server.py:768-770）：

```python
values = json.dumps(workbench.workbench_state.read(), ensure_ascii=True).replace("<", "\\u003c")
self.reply(200, ("window.freehandSavedState=" + values + ";").encode(), "text/javascript; charset=utf-8")
```

三件事都要做：

1. 响应体是 `window.freehandSavedState=<json>;`（无换行、无空格、分号结尾）。
2. **`ensure_ascii=True`**：所有非 ASCII 字符转成 `\uXXXX`。serde_json 的默认输出是 UTF-8，**不会**转义 —— 必须自己写一个 encoder：对 `char > 0x7F` 输出 `\u{:04X}`，BMP 外的码点输出 UTF-16 代理对（`\uD83D\uDE00`）。否则含中文工作台状态时字节不同。
3. **`<` → `\u003c`**：防 `</script>` 提前闭合。**顺序很重要**：先做 2 再做 3（`<` 是 ASCII，在第 2 步不受影响；但若先做 3，第 2 步的实现不会碰 `\u003c`）。等价地说：最终字符串里不能出现裸 `<`。
4. `Cache-Control` 只有 `no-store`（没有第二个，`headers=None`）。
5. 它**在鉴权之后**（741 的静态检查之前是 737 的 allowed），但**不在**任何 `/api/sessions` 分支里——是独立路由。

---

## 3. 鉴权（0.1.4：Bearer + ticket）

> 0.1.4 没有 cookie。任何按 cookie 实现此节的代码都会与当前 `web/` 不兼容。

### 3.1 `allowed(changing, query, path)` 的步骤

按源码 `server.py:785-801`：

1. `own_host()`：`Host` 必须是 `127.0.0.1:<port>` 或 `localhost:<port>`；
2. `Origin` 存在时必须属于同一集合；
3. `changing`（POST）时 `Content-Type` 分号前必须严格等于 `application/json`；
4. `changing=False` 且 query 有 `ticket` 且 `hub.ticket_allows(ticket, path)` → 放行；
5. 否则只认 `Authorization: Bearer <token>`；
6. `hmac.compare_digest`。

Rust 的 `AllowedGet` 只做 1/2/4/5/6；`AllowedPost` 做 1/2/3/5/6。**不解析 cookie。**

### 3.2 ticket 的发行与校验

- `GET /api/ticket?scope=…&held=…` → `{"ticket": “…”, "expires_in": 1800.0}`。
- `scope` 只接受 `/api/workbench/bootstrap.js` 或 `^/api/sessions/[A-Za-z0-9_.-]+/$`。
- `issue_ticket(scope, held)`：清过期；`held` 仍有效且同 scope 时续期，否则 `token_urlsafe(24)`。
- `ticket_allows(ticket, path)`：
  - bootstrap scope 只允许精确路径；
  - session scope 只允许下一段 ∈ `{images, queued-images, file, pdf, events}`；
  - 其它一律 false。
- `GET /api/sessions/{sid}` 返回 `asset_ticket` 与 `asset_ticket_expires_in`。

### 3.3 失败响应：GET 文本 vs POST JSON

- GET 鉴权失败：403，`text/plain; charset=utf-8`，正文
  `Open Freehand with the address \`freehand web\` printed; this one carries no sign-in.
`。
- POST 鉴权失败：403，JSON `{"error":"This request did not come from Freehand's own page.","code":"forbidden"}`；
  **先 `close_connection=True`、不读 body**。
- 业务失败仍必须 409，不能 403。

### 3.4 `GET /?token=` 与静态资源

`do_GET` 在 `allowed()` **之前**：

1. `/api/model-icons/*.svg`：只做 Host 检查，命中返回 SVG；
2. `STATIC`：只做 Host 检查，命中返回文件；
3. `GET /` 且 query 有 `token`：`hmac.compare_digest`，对则返回页面 **200**，错则 403
   `This link is not valid for the running server.
`。

**没有 303、没有 Location、没有 Set-Cookie。** 页面由 `auth.js` 从地址中取 token 后存本 origin，再清掉地址栏参数。

### 3.5 403 与 409 的分工（前端把人命押在这上面）

- **403 只能表示「调用方没资格」**：Host/Origin/Content-Type/token 任一失败，以及带 token 的引导链接无效。
- **409 表示「业务上现在不行」**：`ControlError` / `SettingsError` → `{"error": msg, "code": "refused", "detail": str}`（758-759、975-976）；`ApiError(409, msg, code=...)` 用于 `needs_trust`（628-629）、`folder_busy`（1091-1093）、`shutdown busy`（997）、`file-action` 系统调用失败（211-213）等。
- **400/404/413/415/502** 依次给参数错/不存在/过大/类型不支持/上游失败。
- 500 用固定文案 + `detail`（647-652）。

前端 `app.js:114`：**401 或 403 → `code:"stale"` → 整页提示「服务器重启了，请重开地址」**。所以业务失败写成 403 的后果是「用户做错一件小事，页面叫你重开服务器」。这条要写进代码评审 checklist，并且有回归测试（§5.4）。

---

## 4. 并发与 Agent 绑定

### 4.1 懒加载字典：`DashMap` 不是正确答案

源码（server.py:222-223, 257-264）：

```python
def controller(self, sid):
    with self.lock:                                  # ← 一把锁，锁住整个「查-建-存」
        if sid not in self.controllers:
            d = sessions_dir() / sid
            if "/" in sid or sid in (".", "..") or not (d/"session.json").is_file():
                raise ApiError(404, "No such session.")
            self.controllers[sid] = Controller(d, ...)   # 构造发生在锁内
        return self.controllers[sid]
```

关键事实：**构造在锁内**。`Controller.__init__` 会做 IO（`Agent(session_dir)`、`agent.start()` 读 transcript、`Snapshots`、写 `.state`、起 `watch` 线程，control.py:197-243）。这保证了「同一个 sid 并发请求只构造一个 Agent」——若构造两次，两个 `Agent` 会抢同一份 `session.lock`，在 Linux 上第二个直接 `SessionBusy`，在 Windows 上无锁（`fcntl is None`）→ 两个进程写同一份 journal，**损坏 transcript**。

`DashMap` 的问题：它的价值是「分段锁 + 无全局锁」，但你要的恰恰是**全局互斥的一次性构造**。用 `DashMap::entry` 在 entry 锁里做 `agent.start()` 会把整个 shard 阻塞，且 `entry` 的 guard 跨 `.await`/重入会死锁。收益为零，风险更高。

推荐结构（与 Python 语义 1:1）：

```text
controllers: tokio::sync::Mutex<HashMap<String, ControllerSlot>>
enum ControllerSlot { Ready(Arc<Controller>), Loading(Arc<tokio::sync::OnceCell<Arc<Controller>>>) }
```

`controller(sid)`：

1. 加锁，`Ready` → clone Arc 返回；不存在 → 插入 `Loading(cell)`；`Loading` → clone cell。
2. 释放锁。
3. `cell.get_or_try_init(|| async { spawn_blocking(|| Controller::new(dir, cwd)).await }).await` —— **构造放 `spawn_blocking`**，不阻塞 reactor。
4. 成功后把槽位换成 `Ready`（再拿一次锁；用 `Arc::ptr_eq` 校验没被别人换掉）。
5. 失败（404 / 构造错误）→ 把槽位删掉（否则一个坏 sid 永久占用「Loading」），错误原样上抛。

路径安全校验（261）：`sid` 不含 `/`、不是 `.`/`..`、`<sessions_dir>/<sid>/session.json` 是**文件**。Rust 里再加一层 `canonicalize` 后的前缀校验（Python 没做，但 `sid` 已经排除了 `/`，等价；**多做的校验会改变行为**——例如符号链接目录 Python 是放行的，Rust 若 canonicalize 后比对前缀会拒绝。建议**不要加**，保持 1:1，除非登记为安全增强）。

`Arc<Controller>` 的必要性：SSE 连接、POST handler、`Hub::busy()`（遍历）、`remove()`（pop）都要并发持有。Python 靠 GIL + 一把锁；Rust 靠 `Arc` + 内部 `Mutex<Inner>`。

### 4.2 每轮独立线程 → 每轮一个 `tokio::task`

源码 control.py:520-548：

```python
with self.lock:
    if self.busy: ... 入队, return "queued"
    ...
    self.busy = True; self.asked_at = now()
self.emit({"type":"user", ...})
self.worker = threading.Thread(target=self.work, args=(text, images), daemon=True)
self.worker.start()
return "started"
```

Rust 侧有个根本约束：`Agent::submit` 是**阻塞**的（同步 HTTP + 流解析 + 执行子进程）。所以不能直接 `tokio::spawn`，必须：

- `tokio::task::spawn_blocking(move || controller.work(text, images))`，且 `Controller` 内部用 `std::sync::Mutex`（**不是 `tokio::sync::Mutex`**，因为在 `spawn_blocking` 里不能 `.await`）。
- 或者把 Agent 改成 async（超出 M6 范围，属于 M3 的接口决定）。

选 `spawn_blocking` + `std::sync::Mutex`。这带来两个必须注意的点：

1. **不要在持有 `std::sync::Mutex` 时 `.await`**。`emit` 是同步的，天然没问题；`state()` 也同步。SSE 的 `subscribe` 是同步的。唯一需要 `await` 的地方（`spawn_blocking` 的 JoinHandle）在锁外。用 `parking_lot::Mutex` 也可以，但**只用 `std::sync::Mutex` 就够**，别引入不必要依赖。
2. `busy` 的读写在锁内（521, 543, 626-628），与 Python 一致。

`work()` 的 `finally`（623-645）是**最容易漏掉语义的地方**，顺序不能变：

```text
finally:
  tail.stop()
  lock { mine(); busy=false; stopping=false;
         if deferred: emit returned{...}      // 失败轮次不吞后续消息
         queued.clear(); waiting.clear(); deferred.clear();   // ← 注意在 returned 之后
         problem = apply_pending()
         state = self.state()
         stopped = 交换(_interrupted_event, None)
         if stopped: emit(stopped + state)    // 中断回执先于 idle
         emit(idle + state + problem?)
  }
```

要点：

- `returned` 必须在 `clear` **之前**（632-638）——先读后清。
- `_interrupted_event` 先于 `idle` 发出（642-645）。注释（641）说明理由：「A visible "Stopped" receipt must mean rewind is safe, not that cleanup is still busy.」——用户在页面上看到「Stopped」时，rewind 必须已经安全。Rust 里 `_interrupted_event` 用 `Option<Value>`，在 `turn()` 的 `Cancelled` 分支写入、在 `work()` 的 finally 取出。
- `apply_pending()`（647-655）：轮中改的模型/effort 在这里落地，失败返回 `problem` 字符串塞进 `idle`。

### 4.3 锁的粒度：一把 `Inner` 锁，还是拆成几把？

Python 是 `RLock` 一把（control.py:208），保护 `listeners/buffer/busy/queued/waiting/deferred/pending`。

Rust 建议**一把 `std::sync::Mutex<Inner>`**，原因：

- `emit`（锁内改 seq/buffer/doing/retry/transport_notice，然后拷 listeners）、`subscribe`（锁内读 buffer + 注册）、`state()`（锁内读 queued/waiting）、`send`（锁内改 busy/queued/waiting）都在这把锁上，彼此有交叉（`send` 里 `busy` 判断后要 `emit` queue_changed，而 `emit` 要锁）。拆锁会重现 Python 靠一把锁避免的竞态。
- 临界区都很短（clone 一个 Vec、push 到 deque），`std::sync::Mutex` 的争用可忽略。**不要**为了「性能」换成 `RwLock`：`emit` 是写、`state` 是读，但两者在同一轮里高频交替，`RwLock` 的写饥饿会让 SSE 抖动。
- **不要把 `Agent` 放进这把锁**。`agent.items` 等由 Agent 自己保护（Python 也是：`state()` 读 `agent.items` 时不在 Controller 锁里，289-312 只在 293-294 短暂取 queued/waiting）。
- 重入：Python 的 `RLock` 允许 `state()` 在 `emit` 锁内被调（`emit` 的 `turn_end` 分支没有调 `state()`，但 `watch()` 在锁内调 `state()`：402-417）。Rust 用 `std::sync::Mutex` **不可重入**，所以 `watch()` 里必须写成「锁内取数据 → 出锁 → 调 emit」，像 402-417 那样。这是从 `RLock` 直译必然踩的坑，**每个 `with self.lock` 块都要逐个检查是否嵌套调用了会再取锁的函数**（`state()`、`emit()`、`apply_pending()`、`configure()` 都是「会再取锁」的函数）。

### 4.4 steer / queue 分流（state 机，不是 flag）

源码 control.py:511-548（入口）与 600-622（轮尾）：

```
send(text, images, mode):
  mode ∉ {steer,queue}            → ControlError("Message mode must be steer or queue.")   [514-515]
  text = strip; 空且无图          → ControlError("The message is empty.")                   [516-519]
  文本为空 → "(see the image)"                                                              [519]
  lock:
    busy?
      ├ 是: parts = [image_part(d) for d in images]
      │      attachments = [{name, picture: store_image(对 queue 目录)} ...]
      │      queued.append(text)
      │      waiting.append({id: uuid4.hex, text, mode, images: attachments})
      │      mode == queue ? deferred.append((text, images)) : agent.queue_message(text, parts)
      │      emit(queue_changed{state}); return "queued"
      └ 否: locked_elsewhere() → elsewhere=True; ControlError("...another Freehand window...")  [533-536]
            credentials_problem → ControlError(problem)                                        [537-539]
            invalidate_suggestion(); agent.reset_cancel(); stopping=False
            busy=True; asked_at=now()
  emit(user{text, images:len, n:len(asked())})                                                 [545]
  spawn(work(text, images)); return "started"
```

要照抄的语义：

1. **忙时一律先入队**（`queued` 与 `waiting` 都加，不管 mode），再按 mode 分流。`queue_changed` 只发一次。
2. `steer` → `agent.queue_message(text, parts)`：在模型**下一步**送达，`observe("delivered")` 时补发一条 `user{queued:true, queue_id}`（452-459）。
3. `queue` → 只进 `self.deferred`；当前轮结束后由 `work()` 的循环起**新一轮**（603-622）。`deferred` 是 `Vec<(String, Vec<(String,Vec<u8>)>)>`，`queue` 的图片**先存到 `<session>/.state/queue/images/`**（523），避免与当前轮的 `images/` 混。
4. `waiting` 里的 `id` 是 `uuid4().hex`（32 位无横线），前端 `unqueue` 用它（1115）。
5. `work()` 轮尾的循环（603-622）有三种来源，**优先级**：`agent.take_pending(limit=1)`（steer 被模型消费后剩下的）→ `self.deferred.pop(0)`（queue）→ 结束。取到后 `forget_waiting(text, mode)` 从 `waiting/queued` 移除，再发一条 `user`。
6. `forget_waiting`（550-557）：**按 (text, mode) 精确匹配**，`latest` 反向找。这是为了「一条相同文本在另一种 mode 下排队时不会被误消费」。

`unqueue`（559-588）是全文件最绕的函数，必须整段移植（不能只做「按 id 删一条」）：

- 给了 `queue_id` 但在 `waiting` 里找不到 → `ControlError("The model has read it already.")`（563-564）。
- `entry` 是 queue 模式（或 entry 为 None）→ 在 `deferred` 里倒着找（按 id 或文本），删掉、同步从 `waiting`/`queued` 移除、发 `unqueued`。
- steer 模式：若同文本有多条，**必须先撤回最后一条**（581-583 `Take back the newest matching message first.`）。
- 最后 `agent.unqueue(text)` 失败（模型已读）→ `ControlError`。

### 4.5 其他必须保留的「阻塞点」

| 位置 | Python 行为 | Rust |
|---|---|---|
| `POST /shell`（790-829） | handler 内**同步**执行命令，HTTP 响应要等到命令结束，响应体就是 `shell` 事件（827-828） | 必须 `spawn_blocking` 并 `await`（不能 fire-and-forget，前端拿这个响应体） |
| `interrupt()`（762-778） | 若有 `!command` 在跑，只停它并**直接 return**（不置 stopping）；否则置 `stopping`、首次发 `stopping`、再 `agent.cancel()` | 同序 |
| `follow_output`（467-508） | 每 0.2s 读输出文件，跳过首行命令本身，断在第一个换行 | `tokio::time::interval` + `AsyncSeek`，或 `spawn_blocking` 循环 |
| `watch`（387-417） | 每 0.5s 看 journal 大小，变了发 `external` | `tokio::spawn` + interval；`locked_elsewhere` 在 Windows 恒 false（367，`fcntl is None`） |
| `Hub.busy()`（230-232） | 遍历 `controllers.values()` 看 `c.busy` | `iter().any(|c| c.busy())`，注意锁顺序：拿 `controllers` 锁后逐个读 `Controller.busy`（读 `Inner` 锁）——**不要反向**，否则与 `send` 里可能的 `Hub` 锁构成 ABBA |
| `Hub.remove`（551-572） | 从 `controllers` pop 后再 `shutil.move` 到 `trash/` | 同序；`pop` 后 `c.closed = true`，SSE 连接靠 `closed` 或 sender 断开退出 |

---

## 5. 验证方案

原则：**能自动断言的都自动断言；不能的（真实浏览器）缩到最小并单独标记**。Python 侧没有这些测试，所以 Rust 侧是新增资产，不要期待「照抄 test」。

### 5.1 57 条路由：表驱动 + `oneshot`

不需要起端口，axum 的 `tower::ServiceExt::oneshot` 直接驱动 `Router`，快且可并行。

```text
struct Case { method, path, body: Option<Value>, headers: Vec<(&str,&str)>,
              want_status: u16, want_ctype: &'static str,
              want_keys: &'static [&'static str],   // 顶层键集合（等于，不是包含）
              want_code: Option<&'static str>,      // 错误壳的 code
              want_body: Option<&'static str> }     // 逐字文本（403 用）
```

四条测试：

1. **`routes_are_complete`**：一张 `const ROUTES: [Case; 57]`，断言条目数 == 57，且每个 `(method, path_template)` 能命中（`want_status != 404` 或显式 `want_code == "error"`）。这条防「少注册一条路由」。
2. **`status_codes`**：逐条 `oneshot`，断言状态码。需要最少 fixture（见 5.5）。
3. **`body_shapes`**：对成功响应，断言**顶层键集合相等**（`want_keys`）。这是「结构断言」，不是值断言：
   - `GET /api/state` → 22 个键（overview 顶层键：version/message_modes/cwd/no_project/home/sessions/model/reasoning_effort/models_scope/service/connection/projects/projects_total/pinned/trust/project/efforts/default_efforts/theme/show_thinking/ready/git）
   - `GET /api/sessions/{sid}` → `{state, history}`；`state` 内部 33 个键（control.py:295-312）要单独断言一层；
   - `GET /api/workbench/bootstrap.js` → `text/javascript; charset=utf-8` + body 以 `window.freehandSavedState=` 开头、以 `;` 结尾；
   - 错误壳：`{error, code}` 或 `{error, code, detail}` 或 `{error, code, project}`（needs_trust）。
   键集合相等能抓住「多/少字段」，比逐个 `.get()` 强。
4. **`error_contracts`**：逐条造错误，断言状态 + 逐字文案 + code：
   | 触发 | 期望 |
   |---|---|
   | 无 token GET | 403 + `text/plain` + 精确文本（737-739）|
   | 无 token POST | 403 + JSON `{"error":"This request did not come from Freehand's own page.","code":"forbidden"}` + `Connection: close` |
   | `Content-Type: text/plain` 的 POST（带对 token） | 403（不是 400/415）|
   | 坏 Host | 403 |
   | 异源 Origin | 403 |
   | `Content-Length: abc` | 400 `Invalid Content-Length header.` |
   | `Content-Length: 999999999` | 413 `The request is too large.` |
   | body 非 JSON | 400 `The request body is not JSON.` |
   | body 是 `[]` | 400 `The request body must be a JSON object.` |
   | 未知路径 | 404 `Not found.` / code `error` |
   | `GET /index.html` | 404（不在 STATIC）|
   | `POST /api/sessions/{sid}/message` 空文本无图 | 409 + code `refused` + `The message is empty.` |
   | `POST /api/sessions` 未信任目录 | 409 + code `needs_trust` + `project` 字段 |

### 5.2 SSE：reqwest 流式读，断言帧序列

用真实 `TcpListener` + `reqwest::Client::get().send()`，然后 `resp.bytes_stream()` 逐块拼 buffer、按 `\n\n` 切帧。写一个 `SseReader { buffer: String }` 辅助，暴露 `next_frame() -> Option<Frame> { id, event, data }`。

用例清单（每条独立 `#[tokio::test]`）：

1. **`first_frame_is_hello`**：连上后第一帧 `id: 0`、`data` 解析为 `{"type":"hello","state":{...},"resumed":false,"seq":0}`。断言 `state` 的键集合。
2. **`ping_is_a_comment_every_interval`**：`ServerConfig.ping = 50ms`，读 300ms，断言至少 3 帧是 `: ping` 注释（**无 `id:`、无 `data:`**），且期间没有别的帧。这条同时验证「`KeepAlive::text("ping")` 而不是默认空注释」。
3. **`replay_after_header`**：连 A 收到 hello(seq=0) 后断开；期间 emit 3 条（`seq` 1..3）；用 `Last-Event-ID: 0` 重连 → 第一帧 hello 的 `resumed == true`、`seq == 3`，随后 3 帧 id 严格 1,2,3。
4. **`after_query_param`**：同上但用 `?after=0` 且不带头。
5. **`header_beats_query`**：带 `?after=0` + `Last-Event-ID: 2` → 从 2 之后补（914 的头优先）。
6. **`non_numeric_after_is_none`**：`?after=abc`、`?after=`、`?after=-1`、`?after=1.5` → 全部 `resumed == false`（`isdigit()` 语义，915）。
7. **`history_gap_is_not_resumed`**：不发任何事件就断开，emit 501 条（>500），用 `Last-Event-ID: 0` 重连 → `resumed == false`（285-286 的缺口判定）。
8. **`same_seq_is_resumed_empty`**：`Last-Event-ID: <当前 seq>` → `resumed == true` 且 hello 后无补发（283-284）。
9. **`future_seq_is_not_resumed`**：`Last-Event-ID: 999999`（> seq）→ `resumed == false`（281-282）。
10. **`atomicity_under_churn`（最关键）**：1 个 emitter task 每 1ms `emit({"type":"text","delta":"x"})` 连续 2 秒；同时 8 个 client task 各循环「连上 → 读若干帧 → 断开 → 带 `Last-Event-ID` 重连」。断言：每个 client 收集到的所有 `seq` **严格递增且无缺口**（除首次连接前就产生的那些）。若「注册与补发」不在同一把锁里，这里必然出现重复或缺口。
11. **`listeners_do_not_leak`**：反复连断 100 次后，`inner.listeners.len()` 回到基线（§1.5.4 的 guard）。
12. **`sse_headers`**：`content-type: text/event-stream; charset=utf-8`、`cache-control: no-store`、`connection: close`、**无 `content-length`**。

时序敏感用例（2/10）用 `#[tokio::test(start_paused = true)]` 对真实 socket 无效，所以**用真实短间隔**（50ms/1ms）而不是 fake clock，容忍度写成断言区间而不是精确值。

### 5.3 「前端零改动」怎么验收

分三层，越往下越贵：

**L1 字节层（必做，CI 常驻）**
- `static_manifest_matches_upstream`：把上游 `E:\Agent\FreeHand\src\freehand\web` 下**被 STATIC 收录的 24 个文件**逐个 SHA256 比对 `crates/freehand-server/web/`。断言数量 == 24，且 `file-icons.LICENSE`、`model-icons.LICENSE` **不在**目录拷贝里（或即使拷贝了也断言 `GET /file-icons.LICENSE` → 404）。
- `themed_bytes`：`GET /` 的 body == `themed(index.html)`；`GET /` 与磁盘 `index.html` 的差异**恰好**是 1 处 `<html lang="en">` → 带 `data-theme`。
- `bootstrap_is_ascii`：body 中**不含任何非 ASCII 字节**，且不含裸 `<`。

**L2 契约层（必做）**
- 5.1 的 57 条 + 5.2 的 SSE。前端 `app.js` 只依赖这些接口的形状，形状对了 L3 才有可能过。
- 一条「前端会发的实际请求序列」回放：从 `app.js` 里摘出启动序列（`GET /` → 24 个静态 → `/api/workbench/bootstrap.js` → `/api/state` → `/api/settings` → `/api/commands` → `/api/sessions/{sid}/events`），用一个 raw HTTP 脚本按序打，断言全部非 4xx 且 content-type 正确。这不依赖浏览器，能进 CI。

**L3 端到端（人工/夜间）**
- 起真实服务（端口 0，读 `address()` 的 token），用 Playwright/Chromium：
  1. `page.goto("/?token=T")` → 断言页面加载成功，`auth.js` 已把 token 存入本 origin 存储且地址栏参数被清除；
  2. `window.freehandSavedState` 已定义；
  3. 页面 `#log` 出现欢迎/空状态（说明 `app.js` 跑起来了，没被 CSP 或缺失静态文件打死）；
  4. 新建会话 → 发一条消息 → 断言收到 `hello`/`user`/`text`/`idle`；
  5. **服务端埋一个访问日志中间件**（只在 `cfg(test_e2e)` 下开），断言关键接口被调用：`/api/state`、`/api/workbench/bootstrap.js`、`/api/settings`、`POST /api/sessions`、`/api/sessions/{sid}/events`、`POST /api/sessions/{sid}/message`。这比「页面看起来对」强得多。
- 兜底：无浏览器环境用 Node 的 `eventsource` 包跑 `app.js` 的核心调用（不完整，但能覆盖 SSE 契约）。

> CSP 是 L3 的隐形守门员：原版 CSP `default-src 'self'`（746-750）意味着**页面引用的每一个资源都必须由 STATIC 提供**。L1 的 24 项清单就是它的执行前提。少一个 `.js` → 白屏，且测试若只断言 200 会漏过（404 也是「有响应」）。所以 L1 必须断言的是「24 项、与会话无关、逐字节」。

### 5.4 403 / 409 回归（前端「stale」的守门）

一张最小回归表，**每次改错误映射都跑**：

| 输入 | 期望 |
|---|---|
| 无凭据 `GET /api/state` | 403，**`text/plain`**，正文以 `Open Freehand with the address` 开头，以 `\n` 结尾 |
| 无凭据 `GET /api/settings` | 同上（证明不是某一条路由的特例）|
| 无凭据 `GET /api/sessions/x/events` | 403（**不能是 200 然后立刻断流**——`EventSource` 若收到 200 会当连接建立，然后 `onerror` → `readyState=CLOSED` 走 `watchServer`，行为不同）|
| 无凭据 `POST /api/sessions` | 403 + JSON + `code:"forbidden"` + `Connection: close` |
| 有凭据 `POST /api/sessions/{sid}/message` 空文本 | **409** + `code:"refused"`（不是 403！）|
| 有凭据 `POST /api/sessions/{sid}/undo` 无可撤销 | **409** + `code:"refused"` |
| 有凭据 `POST /api/sessions` 未信任目录 | 409 + `code:"needs_trust"` + `project` |
| 有凭据 `POST /api/sessions/{sid}/rewind`（`what: "code"`，另一会话占着目录）| 409 + `code:"folder_busy"`（1091-1093）|
| `POST /api/shutdown`（非 daemon，`on_shutdown=None`）| 404（993-995）|
| `POST /api/shutdown`（daemon，busy）| 409 `Something is running here.`（996-997）|

再补一条**静态断言**（防回归到「业务错误用 403」）：源码里所有 `ApiError(403` 的出现次数为 0，403 只出现在 `GET /?token=` 无效（734）与 GET/POST 鉴权失败（738, 965）三处。可以用一个 `grep` 式测试：在 Rust 源码里断言 `.status(403` / `StatusCode::FORBIDDEN` 只出现在 `auth.rs` 与 `root` handler。这条很土，但正是「评审 checklist 自动化」。

### 5.5 fixture 与注入点

要跑通 57 条中的「会话类」路由，需要：

- `sessions_dir/<sid>/session.json`（含 `cwd`、`title`、`updated`、`asked`、`interactive: true`）
- `sessions_dir/<sid>/log/journal.jsonl`（几行 `{"kind":"user","text":"hi","ts":...}`）
- `sessions_dir/<sid>/transcript.json` + `.state/meta.json`（`Agent::start` 要读）
- `sessions_dir/<sid>/config.json`（`model`/`provider`/`workdir`）
- `sessions_dir/<sid>/images/0001.png`（1×1 PNG，给 G16/G17）
- 一个临时 `web_dir`（L1 直接用上游目录，不拷贝）

要「不联网、不碰真模型」：把 `ui.models_now`、`mcp.open_client`、`auth.Store`、`Suggestions.request` 抽成 trait（`Models`, `McpClient`, `Credentials`, `Suggester`），在 `Hub` 里以 `Arc<dyn ...>` 注入。测试用假实现。这是唯一合理的注入点设计——不要在 handler 里 `#[cfg(test)]`，那会让生产和测试走两条路。

对应上游思路：`FreeHand/tests/fakes.py`、`fake_providers.py`（未逐行读，仅作为「假 provider 脚本化」的参考；**不要照抄其接口**，Rust 侧按 trait 重新设计）。

---

## 6. 最容易写错的 5 点

### ① 用 WebSocket 替代 SSE —— 前端直接报废

`app.js:3324` 是 `new EventSource(...)`。`EventSource` 不能设置 `Authorization` 头（所以 §3.2 的 ticket 路径是硬需求）、不能发 `Last-Event-ID` 以外的东西、只认 `text/event-stream` 与 `id:` / `data:` / `retry:` 三种字段行。换成 `ws://` 后：

- `new EventSource("ws://...")` 直接把 URL 当 http(s) 请求发，服务端 400/426，前端 `onerror` → `readyState=CLOSED` → 每秒 `GET /api/ping` 探测 → 通了就「整会话重开」→ **无限刷新循环**；
- 浏览器自动重连 + 自动带 `Last-Event-ID` 这两个能力在 WS 上都要手写；
- 即使你加一个 WS→SSE 的转接层，`resumed` 的真假判定与 `id:` 行仍然要靠服务端 seq，收益为零、多一层故障点。

**后果**：所有依赖实时流的 UI（回复流式、Activity、队列、停止回执）全死，且表现为「页面一直在重连」。这条一旦写错，M6 的「前端零改动」承诺当场作废。

### ② 用 `ServeDir` / `tower-http` 托管静态 —— 语义全变

`ServeDir` 会：每次请求**读盘**、发 `ETag`/`Last-Modified`、处理 `If-None-Match`/`If-Modified-Since` 返回 304、按 `Accept-Encoding` 压缩、默认对未知路径做 **SPA 回退**（配了 `not_found_service` 时）。逐条与源码冲突：

| 源码 | ServeDir |
|---|---|
| 启动时快照，盘上改动不生效（42-48 注释）| 每请求读盘，改盘立即生效 → **新页面配旧 API** |
| 只有 4 种后缀（43-44）| 所有文件，含 `.LICENSE`、`.map` |
| `/index.html` 不在表（47）| 命中 |
| 未知路径 404 JSON（918）| SPA 回退 → 200 index.html |
| 无条件 `no-store`（694）| `max-age`/`ETag` → 304 |

**后果**：三个可观测的坏结果——(a) desktop 的 `development.js:24-25` 靠 404 判断「服务端旧、磁盘新」的补文件机制永久失效；(b) 用户访问 `/index.html` 或 `/nonsense` 得到页面而不是 404，测试与用户直觉都错；(c) `Cache-Control: no-store` 被覆盖，更新后浏览器可能拿旧 JS 配新 API，出现「更新后随机崩」。手写 ~60 行 static handler，别省。

### ③ 把业务失败写成 403 —— 页面谎报「服务器重启了」

`app.js:114`：**401/403 → `err.code = "stale"` → 提示用户重开 `freehand web` 打印的地址**。于是：

- `POST /message` 文本为空返回 403 → 用户看到「服务器已重启」，而实际只是消息空了；
- `POST /undo` 没东西可撤销返回 403 → 同上；
- 前端还会顺手清掉本地状态、重连流，把一个可恢复的小错误放大成整页重置。

正确分工（§3.5）：鉴权/CSRF **只能** 403；业务拒绝 **只能** 409（`refused` / `needs_trust` / `folder_busy`）；参数错 400；不存在 404；类型不支持 415；上游失败 502。**且 GET 失败与 POST 失败的 403 响应体不同**（文本 vs JSON），别为了「统一」把 GET 也改成 JSON——desktop 的导航分支读的是文本。

### ④ SSE 的「注册与补发」不原子，或用 broadcast

前面 §1.5.1/§1.5.2 已详述，这里只记后果：

- **先补发后注册**：补发与注册之间 emit 的事件**永久丢失**。表现是「重连后少一条 tool_end」，而且只在有并发时出现——单连接测试 100% 通过，线上偶发。
- **先注册后补发**：同一条事件**投递两次**。表现是「同一条回复出现两遍」或「工具结果重复」。
- **用 broadcast**：`Lagged` 静默丢最旧事件，且补发窗口与 receiver 容量混淆；`resumed` 永远为 `false` 或永远为 `true`，前端要么整页重载要么永远缺数据。
- **漏掉 `last_seq > seq → None`**：服务重启后 seq 归零，旧客户端的 `Last-Event-ID: 42` 会「补发 0 条但 resumed=true」，前端以为续上了，实际丢了整段。

### ⑤ 路由形状的三个小错，每个都让一片接口 404

1. **`{name}.svg`**：axum 的参数段是**整段**，`/api/model-icons/{name}.svg` 不是合法模式（写成字面量 `.svg` 前缀会匹配不到任何真实请求；matchit 会把它当成「参数段 + 字面 `.svg` 后缀」的语法错误或按字面处理）。结果是 `/api/model-icons/openai.svg` **全部 404** → 模型图标全空（前端不崩，但用户看到一堆缺图）。正确：`/{name}` + `strip_suffix(".svg")`。
2. **把静态注册成 `route("/{name}", get(...))`**：GET 能工作，但 `POST /anything` 得到 **405 而不是 404**；更糟的是它可能吞掉 `/api`（单段）之外的东西——不会吞 `/api/ping`（两段），但 `DELETE /foo` 的行为与源码不同。正确：走 `fallback`，按方法分派（§1.3 R4）。
3. **忘了 `NormalizePath`**：`/api/ping/`（尾斜杠）→ 404。Python 的 `[p for p in path.split("/") if p]` 让它与 `/api/ping` 等价（767）。前端目前不发尾斜杠，但 desktop / 用户手输 / 某些代理会加，且**测试若只测规范路径就永远发现不了**。正确：挂 `NormalizePathLayer::trim_trailing_slash()`（或 fallback 里做同样的 split）。

> 还有一个「不算路由但同样致命」的：**`/` 的 token 分支被鉴权拦截**（§1.4）。若把 `AllowedGet` 加到 `root` handler 上，`GET /?token=T` 会先 403，「重开打印的地址」这条唯一的恢复路径就断了——用户只能重启服务。

---

## 7. 差异登记（原样 vs 建议，二者择一必须写明）

实现时不要默默选一个。每一项都要么「复刻」，要么「偏离 + 测试 + CHANGELOG」。

| # | 项 | 原样 | 建议 | 影响 |
|---|---|---|---|---|
| D1 | `Cache-Control` | 两/三个同名头（append） | 保留 append | 前端不读；测试可断言 |
| D2 | `Server` 头 | `freehand <sys_version>` | 发 `freehand` 或不发 | 无 |
| D3 | `Date` 头 | 自动发 | 不发（或由 hyper 决定） | 无 |
| D4 | `HEAD`/`PUT`/`DELETE` | 501 | 405/404 | 前端不用 |
| D5 | `?token=`（空值） | 键不存在 → 403 文本 A | 若保留空值 → 403 文本 B | **文案不同**，按源码复刻 |
| D6 | `?after=٥`（Unicode 数字） | `isdigit()` 真 → 5 | `u64::from_str` 失败 → None | 极边缘，登记即可 |
| D7 | `?n=abc` 的 `rewind-preview` | `int()` 抛 → **500** | 400 | 源码是 bug，**复刻 500** 或显式登记偏离 |
| D8 | `POST /rewind`、`/branch` 的 `n` 非数字 | `int()` 抛 → **500** | 400 | 同上 |
| D9 | 重复 query 键 | 取**第一个**（`parse_qs` + `[0]`） | `serde_urlencoded`→HashMap 取**最后一个** | 手写解析取首个 |
| D10 | 空 query 值 | 键不存在 | `form_urlencoded` 保留空串 | 影响 `cwd=`/`no_project=`/`token=`，按源码处理 |
| D11 | 会话路径校验 | 只查 `/`、`.`、`..`、`session.json` 是文件 | 可加 canonicalize 前缀校验 | 加了是**行为变化**（符号链接目录），默认不加 |
| D12 | `web/` 读盘 | 启动时 | 启动时（`web_dir` 可注入） | 见 §2.1 |
| D13 | `PING_S` 等常量 | 模块常量 | `ServerConfig` 可注入（默认 15s/0.5s/0.2s） | 测试需要 |
| D14 | `token_urlsafe(24)` | 32 字符 base64url | 同 | 长度/字符集可断言 |
| D15 | `bootstrap.js` | `ensure_ascii=True` | 自写转义 | 否则含中文时字节不同 |

---

## 8. 一页纸执行顺序

1. `static.rs`（快照 + themed + fallback）→ 立刻能跑 L1 字节测试，且不依赖任何 Agent。
2. `reply.rs` / `auth.rs` / `body.rs`（三个 extractor）→ 跑 §5.4 的 403/409 回归表。
3. `sse.rs`（EventLog + subscribe + stream）→ 跑 §5.2 的 12 条（先用 stub Controller 只 emit 假事件，不等 Agent）。
4. `hub.rs` + `control.rs` 的骨架（`state()`、`emit()`、`subscribe()`、`busy`）→ 跑 §5.1 的 body 形状。
5. 逐条填 30 个 GET handler（`file-*` 一组、`sessions` 一组、`workbench` 一组）。
6. 逐条填 27 个 POST handler（`message`/`shell`/`rewind` 最难，放最后）。
7. 接真 Agent（M3 交付后）→ L3 端到端。

第 3 步之前 SSE 就能测完，是因为 SSE 只依赖 `Controller` 的 `seq/buffer/listeners/state`——把这条边界守住，M6 的前 3 天不会有任何阻塞。


> **静态文件实际是 24 个可服务**（`index.html` + 23 个资产），`web/` 目录共 24 个 `.html/.js/.css/.svg` 文件（多出 `file-icons.LICENSE`，不按 4 种后缀服务）。此前本文写"22 个文件"是按路由计数时的不精确说法；**路由计数不变**（静态仍算 G1 一条），"22"这个旧文件数已过期，应统一按 24 理解。
