# FreeHand 浏览器后端 → Rust(axum) 移植规格

源：`E:\Agent\FreeHand\src\freehand\{server.py,control.py,workbench.py,web/index.html,daemon.py}`，
`desktop/{main.js,development.js}`，`web/app.js`（仅作契约核对）。
本文件是工作笔记，行号均指上述 Python 源文件。

> **第一件必须先讲对的事**：`server.py` 里**没有 WebSocket**。整个实时层是 **SSE（`text/event-stream`）**：
> `GET /api/sessions/{sid}/events`（server.py:913-958），前端用 `EventSource`（app.js:3324）。
> 唯一出现 "WebSocket" 字样的地方是 runtime 里模型 API 的传输模式（agent.py:736 `_ws_off`），与本服务无关。
> 用 axum 的 `ws` 来"对齐"会直接让 `app.js` 报废——它一行都不用改的前提正是保持 SSE。

---

## 1. 进程、监听、端口

| 项 | 值 | 出处 |
|---|---|---|
| 实现 | `http.server.ThreadingHTTPServer` + `BaseHTTPRequestHandler` | server.py:33, 1129-1132 |
| 绑定 host | **只绑 `127.0.0.1`**，无 host 参数 | server.py:1132 |
| 端口 | `freehand web --port`，**默认 0 = 让内核挑空闲端口** | cli.py:1092, 769 |
| 线程模型 | 每连接一线程（`daemon_threads=True`）；SSE 长连接各占一线程 | server.py:1133 |
| HTTP 版本 | `protocol_version = "HTTP/1.1"`（keep-alive）；`close_connection` 时显式发 `Connection: close` | server.py:657, 697-698 |
| `Server` 头 | `server_version = "freehand"` | server.py:656 |
| 访问日志 | `log_message` 被置空（不打印） | server.py:773-774 |
| 公开地址 | `http://127.0.0.1:{实际端口}/?token={token}` | server.py:1147-1148 |
| 启动输出 | 人类：两行提示 + `webbrowser.open(url)`；`--json`：**单行** `{"url","version"}` | cli.py:773-781 |

未实现 `do_PUT` / `do_DELETE` / `do_OPTIONS` / `do_HEAD`：这些方法由 `BaseHTTPRequestHandler` 回 **501**（axum 侧应保持只接受 GET/POST，其它方法 405 或 501 均可，前端不用）。

---

## 2. 鉴权 / CSRF / 引导（0.1.4）

> 0.1.4 移除了 cookie：页面把 token 保存在本 origin 的存储里，每个请求用 `Authorization` 发送；浏览器自己加载的
> URL（图片、PDF、EventSource、下载、bootstrap）用短时、路径限定的 **ticket**。0.1.3 的 cookie/303 流程已不存在。

### 2.1 token

- 每进程 `secrets.token_urlsafe(24)`（`server.py:221`），即 24 随机字节的 base64url 无填充，**恰好 32 字符**，
  字符集 `[A-Za-z0-9_-]`。无过期、无轮换，重启即变。
- 页面从 `GET /?token=…` 的地址里拿到它，存进本 origin 的存储（`web/auth.js`）；之后每个 `fetch` 带
  `Authorization: Bearer <token>`。

### 2.2 Host / Origin / 方法

`own_host()`（`server.py:781-783`）：`Host` 必须等于本服务器自己的 `127.0.0.1:<port>` 或 `localhost:<port>`。
这条在**静态文件之前**也执行（防 DNS rebinding）。

`allowed(changing, query, path)`（`server.py:785-801`）按顺序：

1. `own_host()`；
2. `Origin` 存在时必须属于 `own_origin()`（不存在则放过——非浏览器客户端）；
3. `changing=True`（POST）时 `Content-Type` 分号前必须严格等于 `application/json`；
4. `changing=False` 且 query 带 `ticket` 且 `hub.ticket_allows(ticket, path)` → 放行；
5. 否则只认 `Authorization: Bearer <token>`，用 `hmac.compare_digest` 比较。

**没有 cookie 解析，也没有“Bearer 覆盖 cookie”。**

### 2.3 ticket

- `GET /api/ticket?scope=<scope>&held=<ticket>`（`server.py:893-898`）：返回
  `{"ticket": "...", "expires_in": 1800.0}`。`scope` 只允许两种：
  - `/api/workbench/bootstrap.js`；
  - `/api/sessions/<sid>/`（正则 `^/api/sessions/[A-Za-z0-9_.-]+/$`）。
- `TICKET_TTL_S = 1800.0`（30 分钟）。`issue_ticket(scope, held)`（`server.py:251-262`）会：
  - 清掉过期 ticket；
  - 若 `held` 仍是同一 scope 的有效 ticket，就**续期而不是替换**（页面已构建的图片/EventSource URL 继续可用）；
  - 否则生成新的 `token_urlsafe(24)`。
- `ticket_allows(ticket, path)`（`server.py:264-276`）：
  - `bootstrap.js` ticket 只允许该精确路径；
  - session ticket 只允许以该 scope 开头、且下一段属于
    `{images, queued-images, file, pdf, events}` 的路径（`TICKET_ROUTES`），防止复制图片 URL 后读整个会话。
- `GET /api/sessions/{sid}` 的响应额外带 `asset_ticket` 与 `asset_ticket_expires_in`，页面用它加载该会话的图片/事件流。

### 2.4 静态资源与 `GET /?token=`

0.1.4 的 `do_GET`（`server.py:840-877`）在 `allowed()` **之前**处理：

- `/api/model-icons/*.svg`：只做 Host 检查，命中即返回 SVG；
- `STATIC` 表中的路径：只做 Host 检查，命中即返回文件；
- `GET /` 且 query 带 `token`：只与 `hub.token` 比较；对则返回页面（200），错则 403
  `This link is not valid for the running server.
`。**没有 303、没有 `Set-Cookie`。**

未通过 `allowed()` 的 GET 返回 **403** 纯文本
`Open Freehand with the address \`freehand web\` printed; this one carries no sign-in.
`；
未通过 `allowed()` 的 POST 返回 **403** JSON
`{"error":"This request did not come from Freehand's own page.","code":"forbidden"}`，并先 `close_connection=True`、
不读 body。

### 2.5 引导流程

1. 启动打印 `http://127.0.0.1:P/?token=T`；
2. 浏览器打开该地址，后端直接返回页面（200）；
3. `auth.js` 从地址里取出 token，存入本 origin 存储并清除地址栏参数；
4. 页面每个 `fetch` 带 `Authorization: Bearer T`；
5. `EventSource`、图片、PDF、下载无法设 header，先 `GET /api/ticket` 拿 ticket，再带 `?ticket=…`。

> 前端的硬契约仍是：**401/403 一律被解释为“页面来自已重启的服务器”**（`code:"stale"`）。因此业务失败绝不能
> 用 403；鉴权/CSRF 拒绝必须用 403。

## 3. 静态资源服务

### 3.1 构建（server.py:42-48）

```python
WEB   = Path(__file__).resolve().parent / "web"
TYPES = {".html":"text/html; charset=utf-8", ".js":"text/javascript; charset=utf-8",
         ".css":"text/css; charset=utf-8",   ".svg":"image/svg+xml"}
STATIC = {"/" + ("" if p.name=="index.html" else p.name): (p.read_bytes(), TYPES[p.suffix])
          for p in sorted(WEB.iterdir()) if p.suffix in TYPES}
```

语义要点（全部是易错处）：

- **只扫顶层目录**，不递归（`iterdir`，非 `rglob`）——web/ 目前是平铺的。
- **启动时一次性读进内存**。整个进程生命周期内磁盘上的改动**不生效**（注释明说：不把新页面配旧 API）。所以 Rust 侧应
  在启动时把字节快照成 `HashMap<&'static str, (Bytes, &'static str)>`，**不要**用 `ServeDir` 每次读盘。
- 扩展名白名单只有 4 个：`.html .js .css .svg`。因此 `web/` 里 **`file-icons.LICENSE`、`model-icons.LICENSE` 不对外**。
- 当前可服务 **24** 项（`index.html` 映射为 `/`）；`/index.html` **不在**表里（见 3.4）。
- `/api/workbench/bootstrap.js` **不是**文件，是动态生成的（见路由表）。

### 3.2 响应头（server.py:690-702, 745-750）

所有响应（含 JSON、含错误）公共头：

```
Content-Type: <按上表 / 各自指定>
Content-Length: <n>
Cache-Control: no-store
X-Content-Type-Options: nosniff
Referrer-Policy: no-referrer
[Connection: close]        # 仅当 close_connection
```

只在**静态命中**时**额外**加：

```
Content-Security-Policy: default-src 'self'; img-src 'self' data: blob:
  https://www.google.com https://*.gstatic.com;
  frame-src 'self' blob: http://localhost:* http://127.0.0.1:*;
  frame-ancestors 'none'
```

（`img-src` 里的 google/gstatic 是 md.js `webIcon` 取站点图标用；`frame-src` 的 localhost 给 workbench 预览用。）

> **双 `Cache-Control` 怪癖**：`reply()` 无条件先发 `Cache-Control: no-store`，
> 然后 `for k,v in headers.items()` 又把 `Cache-Control` 追加一遍 —— 于是 `model-icons`（`max-age=604800`）
> 与 `/api/sessions/{id}/images/*`（`private, max-age=86400`）实际**发出两个 Cache-Control 头**。
> Rust 侧建议取更严格者（`no-store`）+ 在规格里记明差异；不要假装原样。

### 3.3 主题注入（server.py:49-58）

`GET /` 命中静态后，若 `settings.web_theme ∈ {"light","dark"}`，把
`<html lang="en">` **替换一次**为 `<html lang="en" data-theme="light|dark">`；否则原样。
目的：首屏与开屏动画不等脚本；`desktop/development.js:27-31` 还会用正则 `/^<html[^>]*\sdata-theme="(light|dark)"/m`
从服务响应里把主题读出来，给磁盘版 index.html 补上。**Rust 侧必须复刻这一处字符串替换**，否则桌面端主题闪一下。
settings 读不出来时回落 `dark`。

### 3.4 SPA 回退：**没有**

- 只有 `GET /` 是页面。`GET /index.html`、`GET /anything` → 落到 API 路由 → `404` JSON
  `{"error":"Not found.","code":"error"}`。
- 前端不使用 history API 路由（无深链），所以没有回退需求。若 Rust 侧加了 `fallback_service(index.html)`
  会改变 `/index.html` 与未知路径的行为（前端虽不依赖，但测试与 desktop 的 404-补文件逻辑会受影响：
  `development.js:24-25` 正是拿 **404** 当"服务端旧、磁盘上有新文件"的信号）。

---

## 4. 完整路由表（57 条：30 GET + 27 POST）

约定：`sid` = 会话目录名；查询参数用 `parse_qs` 取**每键第一个值**（server.py:729）。
`?cwd=` 与 `?no_project=1` 是所有"位置"类接口的通用入参，解释见 `Hub.location`（server.py:251-255）：
`no_project=1`（或 body 里 `project: null`）→ `None`（No project）；否则 `folder(cwd or 启动目录)`，
不存在 → 400 `<path> does not exist.`，非目录 → 400 `<path> is not a folder.`。

### 4.1 GET

| # | 方法+路径 | 入参 | 响应 (200) | 其它状态码 |
|---|---|---|---|---|
| G0 | `GET /?token=…` | 查询 `token` | 页面字节（200，见 2.4） | 403 |
| G1 | `GET /` + 24 个静态路径 | — | 文件字节 + MIME + CSP | 仅 Host 校验（静态不鉴权） |
| G2 | `GET /api/workbench/bootstrap.js` | — | `200`，`text/javascript; charset=utf-8`，正文 `window.freehandSavedState=<json>;`（`ensure_ascii=True` 且 `<` → `\u003c`，防 `</script>` 注入，server.py:768-770） | 403 |
| G3 | `GET /api/workbench/{action}` | 见 §9 | workbench 返回的 JSON | 400/404/409（`{"error","code":"workbench"}`） |
| G4 | `GET /api/sessions/{sid}/pdf?path=` | `path` | PDF 字节，`application/pdf`，头 `Content-Disposition: inline` + `Content-Security-Policy: sandbox; frame-ancestors 'self'` | 400/404/413（>30MB）/415 |
| G5 | `GET /api/ping` | — | `{"build":str,"version":str,"busy":bool,"pid":int}`（server.py:784-786） | — |
| G6 | `GET /api/state` | `cwd`\|`no_project`；可选 `projects=<int>`、`all=<换行分隔路径>`、`all_no_project=1` | `overview`（字段见 §4.3） | 400 |
| G7 | `GET /api/models` | `cwd`\|`no_project` | `{"models":[…],"current":str}` | 502 |
| G8 | `GET /api/model-icons/{name}.svg` | 路径名须 `.svg` | SVG 字节，`image/svg+xml`，`Cache-Control: max-age=604800`，`Content-Security-Policy: sandbox; default-src 'none'; style-src 'unsafe-inline'` | 404 |
| G9 | `GET /api/archived` | `path` 或 `no_project=1` | `{"hits":[row,…]}`（归档会话） | — |
| G10 | `GET /api/commands` | `cwd`\|`no_project`，可选 `session=sid` | `{"commands":[{"name","description","kind"}]}` | 400/404 |
| G11 | `GET /api/settings` | `cwd`\|`no_project` | `settings`（§4.4） | 400 |
| G12 | `GET /api/search?q=` | `q`（截断 200 字符），`cwd`\|`no_project` | `{"hits":[…],"projects":[…]}` | 400 |
| G13 | `GET /api/files?q=` | `q`，`cwd`\|`no_project` | `{"files":[str,…]}`（≤30 条；无 cwd 时 `[]`） | 400 |
| G14 | `GET /api/mcp/{name}/tools` | — | `{"tools":[{"name","description"}]}` | 404、502 |
| G15 | `GET /api/sessions/{sid}` | — | `{"state":{…},"history":[…],"asset_ticket":str,"asset_ticket_expires_in":1800.0}` | 404 |
| G16 | `GET /api/sessions/{sid}/images/{file}` | `file` 须匹配 `\d{4}\.(png\|jpg\|gif\|webp)` | 图片字节 + 对应 MIME + `Cache-Control: private, max-age=86400` | 404 |
| G17 | `GET /api/sessions/{sid}/queued-images/{file}` | 同上（目录换成 `.state/queue/images/`） | 同上 | 404 |
| G18 | `GET /api/sessions/{sid}/file?path=` | `path` | 回复中内联图片的原始字节；`Content-Type` 由**字节魔数**判定；`Cache-Control: no-store` | 404/413（>20MB） |
| G19 | `GET /api/sessions/{sid}/file-info?path=` | `path` | `{"path","name","can_open","can_preview","reveal_label"}` | 400/404 |
| G20 | `GET /api/sessions/{sid}/file-preview?path=` | `path` | 见 §8.2 | 400/404/413/415 |
| G21 | `GET /api/sessions/{sid}/download?path=` | `path` | 字节，`application/octet-stream`，`Content-Disposition: attachment; filename=download; filename*=UTF-8''<quoted>`，`CSP: sandbox; default-src 'none'; frame-ancestors 'none'` | 400/404/413（>100MB） |
| G22 | `GET /api/sessions/{sid}/changes` | 可选 `commit`、`to`（须匹配 `[0-9a-f]{7,64}`） | `{"files":[…],"patch":str,"label":str}` 或 `{"off":str,…}` | 400/404/409 |
| G23 | `GET /api/sessions/{sid}/rewind-preview?n=` | `n`（int，缺省 -1） | `{"files":[…]}` 或 `{"files":[],"off":str}` | 404/409 |
| G24 | `GET /api/sessions/{sid}/context` | — | `{"items":[{"kind","chars","preview","images","tokens"}],"tokens","window","path"}` | 404 |
| G25 | `GET /api/sessions/{sid}/export?format=md\|html` | `format` | `text/markdown` 或 `text/html` 附件，文件名 `freehand-{title}.{md\|html}`（ASCII `filename=` + `filename*=UTF-8''`），`CSP: sandbox` | 404/409 |
| G26 | `GET /api/sessions/{sid}/models` | — | `{"models":[…],"current":str}` | 404、502 |
| G27 | `GET /api/sessions/{sid}/events` | 可选 `after=<int>`，或头 `Last-Event-ID` | **SSE 流**（§5） | — |
| G28 | 其它任何路径 | — | `404 {"error":"Not found.","code":"error"}` | 404 |
| G29 | `GET /api/ticket` | `scope`、`held` | `{"ticket":str,"expires_in":1800.0}` | 400 |

路由**判定顺序**（server.py:765-918，写 Rust 匹配时按此优先级，别用易撞的 `{action}` 通配）：
`bootstrap.js` → `api/workbench/*`(3段) → `api/sessions/{sid}/pdf` → `api/ping` → `api/state` → `api/models`
→ `api/model-icons/{x}.svg` → `api/archived` → `api/commands` → `api/settings` → `api/search` → `api/files`
→ `api/mcp/{n}/tools` → `api/sessions/{sid}`(3段) → `sessions/{sid}/images|queued-images`(5段)
→ `sessions/{sid}/file` → `sessions/{sid}/file-info|file-preview|download` → `…/changes` → `…/rewind-preview`
→ `…/context` → `…/export` → `…/models` → `…/events` → 404。

（注意 G15 的 3 段分支排在 G16-G27 之后，`/api/sessions/{sid}` 与子路径不会互吞。）

### 4.2 POST

所有 POST：`allowed(changing=True)` → `body()`：`Content-Length` 非法/负 → **400** `Invalid Content-Length header.`；
`>64_000_000` → **413** `The request is too large.`；非 JSON → **400** `The request body is not JSON.`；
顶层非 object → **400** `The request body must be a JSON object.`。
`Content-Length` 缺失按 0 处理，空 body 解析为 `{}`（server.py:707-723）。

| # | 方法+路径 | 请求体 | 响应 (200) | 其它 |
|---|---|---|---|---|
| P1 | `POST /api/model-icons` | `{"models":[str,…]}`（取前 1000，每个截 200 字符） | `{"icons":{…}}` | 400 |
| P2 | `POST /api/workbench/{action}` | 见 §9 | workbench JSON | 400/404/409 |
| P3 | `POST /api/shutdown` | `{}` | `{"ok":true}`，随后进程退出 | **404** 非 daemon 模式；**409** `Something is running here.`（busy） |
| P4 | `POST /api/trust` | `{"cwd":str,"trusted":bool}` | `{"ok":true}` | 400 |
| P5 | `POST /api/sessions` | `{"cwd"\|"project":null,"worktree"?}` | `{"id":sid}` | 409 `needs_trust`（code=`needs_trust`, 带 `project`）/409 配置坏 |
| P6 | `POST /api/projects` | `{"path":str,"remove"?:bool}` | `{"path":str}` | 400 |
| P7 | `POST /api/settings` | `{"key":str,"value":…}` | 全量 `settings` | 400 |
| P8 | `POST /api/login` | `{"service":str,"key"?:str,"default"?:bool}`；`service=="chatgpt"` 时走登录 | chatgpt：`{"signin":{"url","error","done"}}`；否则全量 `settings` | 400 |
| P9 | `POST /api/provider` | `{"service":str}` | 全量 `settings` | 400 |
| P10 | `POST /api/logout` | `{"service":str}` | 全量 `settings` | 400 |
| P11 | `POST /api/mcp` | `{"name",…,"remove"?}` 或 `{"command_line","pairs_line"}` 或 `{"url"}`/`{"argv":[…]}` | 全量 `settings` | 400 |
| P12 | `POST /api/sessions/{sid}/file-action` | `{"path":str,"action":"open"\|"reveal"\|"preview"}` | `{"ok":true}` | 400/404/409/415 |
| P13 | `POST /api/sessions/{sid}/message` | `{"text":str,"mode":"steer"\|"queue","images":[{"name","data":b64}],"pictures":[str]}` | `{"result":"started"\|"queued"}` | 400/404/409/413 |
| P14 | `POST /api/sessions/{sid}/shell` | `{"command":str,"share"?:bool}` | `shell` 事件对象 `{"type":"shell","command","rc","output","shared"}` | 400/404/409 |
| P15 | `POST /api/sessions/{sid}/revert-files` | `{"paths":[str,…]}`（非空） | `{"label":str,"files":[{"status","path"}]}` | 400/404/409 |
| P16 | `POST /api/sessions/{sid}/undo` | `{}` | `{"label","files":[…],"state":{…}}` | 404/409 |
| P17 | `POST /api/sessions/{sid}/rewind` | `{"n":int,"what":"conversation"\|"code"\|"both"}` | `{"text","files":int,"conversation":bool,"pictures":[str],"state","history":[…]}` | 400/404/409（`code="folder_busy"`） |
| P18 | `POST /api/sessions/{sid}/flag` | `{"name":"pinned"\|"archived","on":bool}` | `{"state":{…}}` | 400/404 |
| P19 | `POST /api/sessions/{sid}/branch` | `{"n":int}` | `{"id":sid}` | 400/404/409 |
| P20 | `POST /api/sessions/{sid}/delete` | `{}` | `{"ok":true}` | 404/409 |
| P21 | `POST /api/sessions/{sid}/interrupt` | `{}` | `{"ok":true}` | 404 |
| P22 | `POST /api/sessions/{sid}/unqueue` | `{"text":str,"queue_id":str}` | `{"state":{…}}` | 400/404/409 |
| P23 | `POST /api/sessions/{sid}/suggestion` | `{"turn":str,"cancel"?:bool}` | `{"turn","status","text"}`，`status ∈ {"stale","cancelled","disabled"} ∪ Suggestions.request 的返回值`（control.py:329-338） | 404 |
| P24 | `POST /api/sessions/{sid}/config` | `{"key":"model"\|"reasoning_effort"\|"compaction"\|"progress_updates"\|"next_question","value":…}` | `{"state":{…}}` | 400/409 |
| P25 | `POST /api/sessions/{sid}/title` | `{"title":str}`（空白折叠，截 200） | `{"state":{…}}` | 404 |
| P26 | 其它 | — | — | `404 {"error":"Not found.","code":"error"}` |
| P27 | `POST /api/sessions/{sid}/put-back` | `{}` | `{...put_back,"state":…}` | 404/409 |

### 4.3 错误映射（GET 与 POST 共用，server.py:752-763 / 967-978）

| 异常 | 状态 | body |
|---|---|---|
| `ApiError(status,msg,code=…,**extra)` | `status` | `{"error":msg,"code":code,**extra}` |
| `WorkbenchError(msg,status=400)` | `status` | `{"error":msg,"code":"workbench"}` |
| `ControlError` / `SettingsError` | **409** | `{"error":msg,"code":"refused","detail":str}` |
| `BrokenPipeError`/`ConnectionResetError`（仅 GET） | — | 静默丢弃 |
| 其它异常 | 500 | `{"error":"Something went wrong in Freehand's local service. Try again; if it happens again, Service health in Settings has diagnostics to copy.","detail":"<Class>: <msg>"[:2000],"code":"error"}` |

POST 时若状态为 400/413，还会 `close_connection = True`（可能没读完 body）。

### 4.4 `overview`（`GET /api/state`，server.py:392-420）

```json
{"version":str, "message_modes":["steer","queue"], "cwd":str|null, "no_project":Project,
 "home":str, "sessions":[Row], "model":str, "reasoning_effort":str,
 "projects":[Project], "projects_total":int, "pinned":[Row],
 "trust":bool|null, "project":str|null, "efforts":[str], "theme":"dark|light",
 "show_thinking":"full|titles|off", "ready":bool, "git":bool}
```

`Project` = `{"path":str|null,"name":str,"missing":bool,"sessions":[Row],"count":int,"archived":int}`。
`Row` = `{"id","title","updated","asked","project","branch","calls","busy","pinned","archived"}`（server.py:318-322）。
`ready` = 新会话是否已有可用于签名的凭据（server.py:422-430）。

### 4.5 `settings`（POST 的 P7-P11 返回值，server.py:466-483）

```json
{"credentials":[{"id","label","name","present","source","detail","primary"}],
 "signin":{"url":…,"error":…,"done":…},
 "provider":str,"model":str,"current":str|null,"gateway":bool,"api_base":…,
 "connection_name":…,"connection_credential":{…},
 "values":{"show_thinking","web_theme","notify","progress_updates","next_question"},
 "mcp":[{"name","target","kind":"url|command"}],
 "skills":[…],"instructions":str|null,"home":str,"version":str,
 "paths":{"config":str,"sessions":str}}
```

`values` 的合法取值（server.py:74-76）：`show_thinking ∈ {null,"titles","full","off"}`、
`web_theme ∈ {null,"system","light","dark"}`、`notify ∈ {null,"bell","system","off"}`、
`progress_updates`/`next_question ∈ {null,false,true}`。`value:null` = 删掉该键回默认。

---

## 5. 事件流（SSE）

### 5.1 端点与握手

`GET /api/sessions/{sid}/events`（server.py:913-958，`events()`）。

- 入参 `after=<int>` 或请求头 `Last-Event-ID`（**头优先**，server.py:914）。非纯数字则视为无。
- 无握手、无子协议、无 upgrade（`EventSource` 纯 GET）。
- 响应头：`Content-Type: text/event-stream; charset=utf-8`、`Cache-Control: no-store`、
  `Connection: close`、**无 `Content-Length`**，并置 `close_connection = True`（server.py:928-933）。
  即：**每条 SSE 连接只服务一个请求，之后关闭**（不做 keep-alive 复用）。
- 未发 `X-Accel-Buffering` 之类的头；但每帧都 `flush()`。

### 5.2 帧格式（server.py:946-951）

```
id: {seq}\n
data: {json}\n
\n
```

- `id:` 行**仅当事件对象里有 `seq`** 时发送。`hello` 带 `seq`。
- 心跳：**每 15 秒**（`PING_S=15.0`）无事件时写 `: ping\n\n`（注释行，不产生 message 事件）。
- JSON 用 `ensure_ascii=False`。

### 5.3 开场与补发（server.py:922-937）

在**同一把 `c.lock` 内**完成：取 `missed = c.replay_after(after)`（若 `after` 给了）、
`c.listeners.append(inbox.put)`、读 `hello_seq = c.seq`。这样不丢事件。

首帧（总是）：

```json
{"type":"hello","state":State,"resumed":bool,"seq":int}
```

- `resumed = (missed is not None)`：**只有**"给了 after 且仍在环形缓冲内"才是 true。
- 其后紧跟补发的 missed 事件（按 seq 升序，带各自 `id`）。

`replay_after`（control.py:278-287）：环形缓冲 `buffer` 上限 **500** 条（control.py:226）。
`last_seq < 0` 或 `> seq` → `None`；`== seq` → `[]`（resumed=true，无补发）；
`buffer` 空或 `buffer[0].seq > last_seq+1` → `None`（缺口太老 → 前端整页重载）。

### 5.4 断线重连语义（契约由前端定义，服务端只需满足）

`app.js:3332-3362`：

1. `EventSource` 自动重连，浏览器自动带 `Last-Event-ID`；
2. 重连后收到 `type=="hello"` 且 `greeted` 已为 true：
   - `resumed==true` → 只把补发事件画上去，**继续**用这条流；
   - `resumed==false` → `guard(openSession)(id)`：**整会话重新拉一遍**（`GET /api/sessions/{sid}`）；
3. 首帧 hello（`greeted==false`）→ 正常开始；
4. `onerror`：提示"Connection interrupted — reconnecting…"；若 `readyState===CLOSED`（浏览器放弃，例如服务端拒绝），
   则每秒 `GET /api/ping` 探测（`watchServer`，app.js:3368-3384），通了就整会话重开，`code==="gone"` 时每 3s 重试。
5. 切换会话时前端主动 `stream.close()`。

> 因此：`seq` 必须在 Controller 生命周期内**单调递增且不重置**；`hello` 必须每次连接都发；断线不应导致 4xx。

### 5.5 服务端事件 `type` 全集

`emit()`（control.py:246-276）会给每个事件加 `seq`，同锁内推进 `doing`/`retry`/`transport_notice`，再广播给所有 listener。
下表是**服务端→客户端**的全部 `type`（"来源"= 生成处）。

| `type` | payload（除 `seq` 外） | 来源 | 说明 |
|---|---|---|---|
| `hello` | `state`, `resumed`, `seq` | server.py:934-936 | 每连接首帧，**非** emit 产物 |
| `user` | `text`, `images`:int, `n`?:int, `queued`?:bool, `queue_id`?:str\|null, `pictures`?:[str], `pics`?:[str], `at`? | control.py:545, 458-459, 618-620；history:105-111 | `n` 是该消息在"人发的消息"里的序号（rewind 用）；`pictures` 是会话 `images/` 里的文件名 |
| `text` | `delta`:str | control.py:429 | 正文流式增量 |
| `reasoning` | `delta`:str | control.py:431 | 思考增量 |
| `block_end` | — | control.py:432-433 | 一个输出块结束（`output_item.done`/`completed`/`reasoning_summary_part.done`） |
| `model_call` | `turn`:int | control.py:422 | 一次模型调用开始（清空 `_said`） |
| `tool_start` | `name`:str, `args`:object | control.py:436 | `bash` 会额外触发输出跟随 |
| `tool_end` | `name`, `output`(≤20000 字符，超出截中段), `ok`:bool, `status`:str | control.py:445 | `bash` 的 `status` 形如 `0.3s` / `exit 1 · 0.3s` / `killed after 0.3s` |
| `tool_output` | `delta`:str | control.py:503 | 命令运行中的输出tail（每 0.2s 读输出文件，≤20000 字符，跳过首行命令本身） |
| `turn_end` | `status`, `summary`, `elapsed_s`?；中断时另含 `not_sent`, `give_back`, `returned_images`, `kept`；`SessionBusy` 时含 `not_sent`,`give_back` | control.py:729, 707-709, 715-717 | `status ∈ {"replied","done","error","interrupted"}` |
| `idle` | `state`, `problem`? | control.py:645 | **每轮最后一条**，此时 `busy=false` |
| `stopping` | — | control.py:777 | 首次请求中断时 |
| `queue_changed` | `state` | control.py:531 | 忙时收到新消息 |
| `unqueued` | `text`, `queue_id`\|null, `state` | control.py:577-578, 587-588 | |
| `returned` | `texts`:[str], `images`:[{"name","data":b64,"url"}] | control.py:632-635 | 失败/中断后未被消费的后续消息退回输入框 |
| `changes` | `files`:[str] (≤200), `commit`, `to` | control.py:749 | 本轮改动文件 |
| `external` | `state`, `history`, `done`:bool | control.py:417 | 另一个 Freehand 进程（终端/第二个服务）在跑这个会话 |
| `compaction` | `note`, `state` | control.py:449 | 上下文压缩结果 |
| `compaction_start` | — | control.py:446-447 | |
| `context_edit` | `viewed`?:bool, `you`?:bool, `note`, `tokens_before`, `tokens_after`；`viewed` 真时只有 `viewed`+`note` | control.py:83-88, 451 | 模型改了 transcript |
| `retry` | `reason`, `status`, `wait_s`, `attempt` | control.py:462 | 重试中 |
| `retry_end` | — | control.py:425 | |
| `transport_fallback` | `message`, `detail` | control.py:465 | 传输回退（非 WS 的那一层） |
| `title` | `title` | control.py:594；server.py:1030 | 自动/手动改名 |
| `flags` | `state` | server.py:337 | 另一标签页 pin/archive 了 |
| `deleted` | — | server.py:562 | 会话被删，页面应移开 |
| `suggestion` | `turn`, `status`, `text` | control.py:344 | 下一条建议（`next_question`） |
| `shell_start` | `command` | control.py:811 | `!command` 开始 |
| `shell` | `command`, `rc`:int, `output`, `shared`:bool | control.py:827 | `!command` 结束 |

`State`（control.py:289-312，`hello`/`idle`/`queue_changed`/`external`/`compaction` 都带）：

```json
{"id","title","cwd","busy":bool,"project":str|null,"stopping":bool,
 "retry":obj|null,"transport_notice":obj|null,"elsewhere":bool,
 "pinned","archived","model","reasoning_effort","compaction",
 "progress_updates":bool,"next_question":bool,"suggestion_turn":str|null,
 "provider","account":str,"context_tokens":int,"context_window":int|null,
 "context_share":any,"cost":str,"model_calls":int,"since":float|null,
 "steer":bool,"commands":int,"items":int,"undo_off":bool|str,
 "queued":[str],"queued_messages":[{"id","text","mode","images":[{"name","picture"}]}],
 "pending":{…}}
```

### 5.6 `history`（`GET /api/sessions/{sid}` 与 rewind/external 里）

由 `journal.jsonl` + `messages.json` 重建（control.py:91-149），`type` 取值：
`user`(含 `n`,`images`,`pictures`,`queued`,`at`)、`shared`、`assistant`(含 `at`，被中断时另有 `cut:true`)、
`thought`、`finish`、`context_edit`、`compaction`、`interrupt`、`turn_end`(含 `status`,`summary`,`at`)、
`changes`(含 `files`,`commit`,`to`)、`tool`(含 `name`,`args`,`done`,`ok`,`status`,`output`?,`at`)。

---

## 6. 会话绑定与多会话并发

- `Hub.controllers: dict[sid, Controller]`，`Hub.lock`（`threading.Lock`）只保护这个字典
  （server.py:222-223, 257-264）。
- **懒加载**：`controller(sid)` 先查字典；未命中则校验路径安全：`"/" not in sid`、`sid ∉ {".",".."}`、
  `sessions_dir()/sid/session.json` 必须是文件，否则 `404 {"error":"No such session."}`；
  然后 `Controller(dir, cwd_from_session_json)`。**一旦建好就常驻**（会话目录在 `remove` 时才 pop）。
- `Controller`（control.py:196-243）持有一个 `Agent`（一个会话 = 一个 Agent），
  `RLock` 保护 `listeners`/`buffer`/`busy`/`queued`/`waiting`/`deferred`/`pending` 等。
- **一轮在独立线程**：`send()` 在锁内置 `busy=True`、`asked_at=now`、清 cancel，然后
  `Thread(target=self.work).start()`，返回 `"started"`（control.py:520-548）。
- `Agent.observer = self.observe`（control.py:201）：runtime 的每个 `observe(kind, **data)` 都到这里再转成事件。
- **多页面同会话**：`listeners` 是 `list[callable]`，`emit` 在锁内拷一份再逐个调用，
  单个 listener 抛异常被吞掉（"接口走了不能停轮次"，control.py:272-276）。所以 N 个 EventSource 各自一个 `queue.Queue`。
- **取消**：`interrupt()`（control.py:762-778）——若正跑 `!command` 就停子进程并**直接 return**；
  否则置 `stopping=True`，首次发 `stopping` 事件，然后 `agent.cancel()`（切 socket、杀进程组）。
  `turn()` 里 `Cancelled` → 生成 `turn_end{status:"interrupted"}`，但它**被暂存在 `_interrupted_event`**，
  在 `finally` 里先于 `idle` 发出（control.py:642-645），保证"Stopped"回执出现时 rewind 已安全。
- **steer vs queue**（control.py:511-548, 600-622）：
  - 忙时收到消息：都先 `queued.append(text)` + `waiting.append({id,text,mode,images})` + `queue_changed`，返回 `"queued"`；
  - `mode=="steer"` → `agent.queue_message(text, parts)`，在模型**下一步**送达，`observe("delivered")` 时
    前端收到一条 `user{queued:true}`；
  - `mode=="queue"` → 只进 `self.deferred`，当前轮真结束后由 `work()` 的循环起**新一轮**；
  - `unqueue` 按 `queue_id`（优先）或文本匹配，mode 不混用（control.py:550-588）。
- **跨进程**：`Agent` 用 `fcntl.flock` 在 `<session>/.state/session.lock` 上互斥；Windows 上 `fcntl is None`
  → `locked_elsewhere()` 恒 `False`（control.py:392-395, 363-381）。`watch` 线程每 0.5s 看
  `journal.jsonl` 大小，变了就发 `external`（control.py:387-417）。
- **关闭**：`make_server` 包了 `server_close`，把所有 `controller.closed = True`、取消 suggestions、关 workbench 再真正 close（server.py:1269-1276）。`/api/shutdown` 只在线程里 `httpd.shutdown()`（daemon.py:150）。

> Rust 侧对应：`Hub { token, cwd, controllers: RwLock<HashMap<String, Arc<Controller>>>, workbench, build, active, on_shutdown }`；
> `Controller` 用 `tokio::sync::Mutex` 管事件缓冲与状态，**每轮用 `tokio::spawn`**；
> 广播用 `tokio::sync::broadcast` 时注意 §5.3 的"注册与取 missed 必须原子"，否则 hello 与 live 之间会丢事件。

---

## 7. 会话创建：`POST /api/sessions`（server.py:621-644）

- 若 `workbench.config_problem()` 非空 → **409** `Fix the invalid configuration in Service health before starting a conversation.`；
- 若 `cwd` 存在且 `session.trust(cwd) is None` → **409**，body
  `{"error":"Do you trust the files in this folder?","code":"needs_trust","project":<project_key>}`；
  前端据此弹信任对话框，成功后 `POST /api/trust`；
- `worktree` 给了（且 cwd 有值）→ `gitflow.new_worktree` 建分支+目录，再在其中建会话；
- `session.create(cwd, interactive=True, web=True)`；若该 cwd 之前在侧栏 `hidden` 里，自动 `list_project(…, True)` 恢复；
- 响应 `{"id": <会话目录名>}`。

---

## 8. 附件、预览、图片回流

### 8.1 上行附件（`P13`）

- `images`: `[{name, data}]`，`data` 是 **base64 字符串**（严格 `validate=True`）；坏 base64 → **400** `An image could not be read.`；
- 单张解码后 `> IMAGE_MAX = 4_000_000` → **413** `<name> is larger than 4 MB.`；
- 最多 `IMAGES_MAX = 8` 张（既截 `images` 也截 `pictures` 的合并结果 `images[:IMAGES_MAX]`）；
- `pictures`: 引用**会话里已存过的**图片文件名，须匹配 `^\d{4}\.(png|jpg|gif|webp)$`，否则 **404**
  `An image of that message is no longer there.`；从 `<session>/images/` 读（server.py:611-619）；用于"重发/编辑上一条"；
- `text` 为空且无图 → **409**（`ControlError`）`The message is empty.`；有图无字 → 文本被替换为 `(see the image)`；
- `mode` 非法 → **400** `Message mode must be steer or queue.`；
- 文本以 `/` 开头时先经 `usercommands.expand` 展开（页面自有命令 `PAGE_COMMANDS` 不可被同名命令/技能覆盖，server.py:72-73, 603-609）。

### 8.2 文件预览 `file-preview`（server.py:141-186）

先过 `linked_file` 的白名单根（见 8.4），然后按扩展名：

| 类型 | 结果 |
|---|---|
| `.docx .xlsx .pptx .odt .ods .odp .zip` | **415** `This document type has no inline preview. …`（带 `file` 字段） |
| `.pdf` | 校验头 5 字节 == `%PDF-`，大小 ≤30MB → `{"kind":"pdf","size",…}`；否则 415/413 |
| `.png .jpg .jpeg .gif .webp` | ≤4MB → `{"kind":"image","size",…}` |
| 其它文本 | ≤2MB 且 UTF-8（`utf-8-sig`）且无控制字符（除 `\n\r\t\f`）→ `{"kind":"text","size","text"}` |
| `.csv` / `.tsv` | 同上 + `csv.reader`，每行截 100 列、最多 1000 行 → `{"kind":"csv","size","rows","cut"}` |
| 二进制/非 UTF-8 | **415** `This is a binary file or not UTF-8 text. …` |

### 8.3 图片回流 `/api/sessions/{sid}/file?path=`（control.py:1025-1044）

给 `md.js` 把回复里的 `![alt](path)` 变成 `<img>` 用：

- 去掉 `file://` 前缀，相对路径按 `workdir` 解析，`.resolve()`；
- 必须落在 `{workdir, session_dir, tempdir, /tmp}` 之一（含子目录），否则 **404** `No such image here.`；
- `> 20MB` → **413** `The image is too large to show.`；
- **按字节魔数**判 MIME（`image_mime`），不是图片 → **404** `That is not an image.`。

### 8.4 `linked_file`：路径白名单（server.py:95-130）

`file-info / file-preview / download / pdf / file-action` 共用：

1. 必须是 str、非空、无 `<32` 控制字符；
2. 允许 `file:` URL，但 `netloc ∈ {"", "localhost"}` 且 path 以 `/` 开头；`/C:/…` 在 Windows 上剥前导 `/`；
3. 其它带 scheme 的（非 Windows 盘符）→ 400；
4. `unquote` 后不得以 `//`、`\` 开头；
5. 相对路径按 `agent.cfg.workdir or cwd` 拼接后 `.resolve()`；
6. 必须落在 `{workdir, session_dir, tempdir, /tmp}` 内 → 否则 **404** `This file is outside the session's working, session and temporary directories.`
7. 必须是常规文件 → 否则 **404**。

`can_open` 白名单（server.py:88-91）：图片/PDF 系 + `.txt .md .csv .tsv .json .log .rtf .docx .xlsx .pptx .odt .ods .odp .svg`；
非 Windows 上还要求**没有可执行位**。`can_preview` 仅 macOS + `PREVIEW_FILES`。
`reveal_label`：macOS `Show in Finder`，否则 `Show in folder`。

`file-action`（server.py:189-213）：`open` 未在白名单 → **415**；`preview` 非 macOS → **415**；
拉进程失败/超时/非零退出 → **409**。Windows 上 `open` 走 `os.startfile`，`reveal` 走 `explorer.exe /select,`。

---

## 9. `workbench.py` 的 HTTP 接口面（只列契约，细节另有人负责）

`Hub.workbench = workbench.Workbench(hub)`（server.py:227）。所有 GET/POST 的 `{action}` 由
`workbench.get(action, query)` / `workbench.post(action, data)` 分派；未知 → `WorkbenchError("Not found.", 404)`。

### 9.1 `GET /api/workbench/{action}`（0.1.3：**19** 个；`workbench.py:299-447`，行号以函数名为准）

`connections`、`state`、`health`、`trash`、`workspaces`、`usage`、`tasks`、**`limits`**、**`model-metadata`**、
`advanced`、`skills`、`git-summary`、`scripts`、`files`、`git`、`git-commit`、`git-diff`、`terminals`、`csv`。

> 0.1.3 相对 0.1.1 新增 `limits`、`model-metadata` 两个 GET action（`workbench.py` 的 `if action == "limits"` /
> `"model-metadata"` 分支），0.1.3 前端会真实调用（`web/workbench.js`）。所以 Rust 的 `GET_ACTIONS` 必须 19 条，
> 回退到 17 会让这两个功能 404。

主要响应形状（Rust 侧照抄字段名）：

- `health`：`{version,pid,started,busy,build,home,git,disk_free,ui_bytes,terminals,config_ok,config_error}`
- `state`：`workbench_state.read()` 的扁平 KV（`freehand.*` 键）→ 也用于 `bootstrap.js` 与 `POST state` 的增量
- `files`：`{root,folder,items:[{name,path,directory,bytes,modified,symlink}],cut}`（截 2000）
- `git`：`git_status(cwd)`；`git-diff`：`{patch(≤400k),cut,path}`；`git-commit`：`{patch,cut}`
- `terminals`：`{items:[t.read(after)]}`（按 `owner==sid` 过滤）
- `csv`：`{rows,cut,path}`
- **`limits`**：`{items:[{id,name,**state**,plan?,source?,manage?,windows?:[{id,minutes,used_percent,resets_at}],detail?,install?,login?,can_install?}]}`
  （0.1.3 新增；`limits.py` 的每个 reader 只对有凭据且有 reader 的服务出行，**绝不估算**；`state ∈ ok|missing|signed_out|error`）
- **`model-metadata`**：`{model,metadata}`（0.1.3 新增；`model` 必须是字符串且 ≤500，否则 400 `Invalid model ID.`；
  `metadata` 来自 `session.model_metadata(model)`，缓存优先）
- `usage|tasks`：`{items:[…],note}`（row 额外 `cost,cost_known,model,input,output,status,seen,summary`，
  忙时加 `since,doing,steps,commands`）

### 9.2 `POST /api/workbench/{action}`（0.1.3：**18** 个；`workbench.py:457-637`，行号以函数名为准）

全局锁：除 `state/endpoint-key/advanced/connection/connection-models/limits-install` 外都进 `self.lock`
（0.1.3 的 `limits-install` 明确写着 "not under the lock"，因为它等 npm，耗时以分钟计）。

`connection`、`connection-models`、**`limits-install`**、`state`、`restore`、`cleanup`、`purge`、`endpoint-key`、
`advanced`、`skill`、`repair-config`、`scripts`、
`terminal`（子操作 `start|input|resize|close`）、`open-folder`、`editor`、`save-as`、`promote`、
`git`（子操作 `stage|unstage|discard|commit|commit-all|commit-push|push-auto|create-pr|merge-back|remote-add|remote-remove|branch-delete|fetch|pull|push|switch|branch|merge|worktree-add|worktree-remove|stash|stash-pop`）。

> **计数口径（0.1.3）**：workbench 是 **19 GET / 18 POST**。旧用户口径"19 是全站 POST 总数"是 0.1.1 时代的算法
> （17 个 workbench + 2 条 Web 路由 `POST /api/model-icons`、`POST /api/shutdown`）；按同一算法 0.1.3 是
> **18 + 2 = 20**。本文件 §4 的 **57** 条路由编号（30 GET + 27 POST）是另一套全站计数，三者不要混用。
> **`limits-install` 专属契约（0.1.3 新增）**：body `{service:str, confirm:true}`（`confirm` 必须是真布尔，
> 字符串拒绝：`Confirm the installation first.`），返回 `{ok:bool, detail:str}`；它跑 `npm install -g @openai/codex`
> （命令固定，页面输入不参与拼命令），最多等 300s，**不进 workbench 全局锁**（`workbench.py` 的 `post()` 把它列在
> 免锁名单里，"minutes of npm: not under the lock"）。

> 这些 action 的语义、校验与副作用是另一位同事的范围。此处只要求：**路由形状**
> （`/api/workbench/{action}` + JSON body + `{"error","code":"workbench"}` 错误壳）与上表 action 名单齐全，
> 且 `GET` 与 `POST` 走两套不同分派（同名 action 语义不同，如 `state`：GET 读全量、POST 打增量补丁）。

`Terminal.read(after)` 返回的终端对象、`workbench_state.patch(changes, client, seq)` 的合并语义、`gitflow.*`
都不在此文件范围内。

---

## 10. 与 Electron `desktop/` 的接口契约（只需这些）

1. **启动握手**：desktop 执行 `freehand web --background`，读 stdout **第一行 JSON**
   `{"url","version","reused","stale"}`（daemon.py:76-121；desktop/main.js:100-110 只读 `.url`）。
   约束：`url.protocol=="http:"`、`url.hostname=="127.0.0.1"`、`url.searchParams.get("token")` 非空，否则
   desktop 判为"invalid local service address"。超时 45s（main.js:96）。
2. **Bearer 鉴权**：desktop 全部请求用 `Authorization: Bearer <token>`（main.js:335-344, updates.js:107-117），
   不依赖 cookie。**Bearer 是硬需求；EventSource/图片/PDF 另用 `/api/ticket`。**
3. **心跳**：每 60s `GET /api/ping`，连续 2 次失败就重启服务并 reload（main.js:116-137）。
   `ping.build` 与本地 `build_id()` 比较决定是否换新服务；`ping.busy` 为真时**保留旧服务**不打断正在跑的轮次
   （daemon.py:83-87）。
4. **关停**：`POST /api/shutdown`（空 body `{}`），**只在 daemon 模式**存在（`hub.on_shutdown` 为 None 时 404）；
   `busy` 时 **409** 拒绝（server.py:993-999）。desktop 会容忍该请求本身的连接中断（daemon.py:88-92 注释）。
5. **页面导航**：desktop 用 `webRequest`/自定义协议拦 `GET /`：带 `?token=` 且 200 → 直接加载（0.1.4 不再 303）；并且会从服务响应的 `<html data-theme="…">` 里取主题补到磁盘版页面上
   （development.js:27-31）。→ §3.3 的主题注入是 desktop 的依赖，不是可选优化。
6. **凭据落盘**：`~/.freehand/web.json`，内容 `{url,token,pid,build,version,started}`，`chmod 0600`，
   原子写（daemon.py:130-141）。Rust 侧若保留 daemon 行为需照抄该文件格式（desktop 只依赖 `url`/`token`）。
7. **404 语义**：`development.js:24-25` 把"静态文件 404"当作"服务端比磁盘旧"的信号，用于从磁盘补文件。
   所以 Rust 侧**不要**为静态路径返回非 404 的错误页。

desktop 到后端只碰这 3 个 API：`/api/ping`、`/api/workbench/state`、`/api/shutdown`（main.js:344-355, updates.js:107-117）。

---

## 11. 200 字摘要

FreeHand 的浏览器后端是标准库 `ThreadingHTTPServer`，只绑 `127.0.0.1`、默认随机端口，用「启动时生成的
token + `Authorization: Bearer` + `/api/ticket` 的短时路径票据 + Host/Origin 校验 + POST 强制 `application/json`」把接口
锁给本机本人；静态资源在 Host 检查后、鉴权前直接服务。实时层**不是 WebSocket 而是 SSE**
（`/api/sessions/{sid}/events`，`id/data` 帧、15s 注释心跳、`Last-Event-ID` 补发、500 条环形缓冲、首帧 `hello{state,
resumed,seq}`）。静态资源启动时读进内存、只认 4 种后缀、全量 `no-store`、`/` 注入 `data-theme`、无 SPA 回退。
一个会话一个 `Controller`+`Agent`，懒加载进 `Hub.controllers`，每轮独立线程，事件经 `seq` 单调递增后广播给所有
listener；忙时消息分 `steer`（下一步送达）与 `queue`（下一轮）。错误壳固定为 `{"error","code"[,"detail"]}`。

## 12. Rust 侧最容易走样的 3 点

**① 把实时层换成 WebSocket。** 前端是 `new EventSource(...)`（app.js:3324），且依赖三件套才能正确恢复：
`hello.resumed` 的真假（只有"给了 `Last-Event-ID`/`after` 且缺口仍在 500 条缓冲内"才为真）、`id:` 行由
**事件里的 `seq` 字段**决定是否发出、以及"注册 listener 与取 missed 在同一把锁内"（server.py:922-927）。
换成 ws 或广播时先注册后补发，会让重连后要么丢事件、要么永远 `resumed=false` 导致整页重载。

**② 用 `ServeDir`/tower-http 兜静态资源。** 原实现是**启动时内存快照**、只扫顶层、只认
`.html/.js/.css/.svg`、`/index.html` **不在**表里（只有 `/`）、**没有 SPA 回退**（未知路径 404 JSON）、
且把 `no-store` 与 `model-icons`/`images` 的缓存头**重复发两个**。`ServeDir` 会读盘、加
`ETag/Last-Modified`、默认做条件请求与回退，把语义全改了，还会让 `desktop/development.js` 的 404-补文件
机制失效。另外 `GET /` 的 `<html lang="en">` → 加 `data-theme` 这一处字符串替换必须保留（desktop 靠它取主题）。

**③ 把 403 当通用错误码。** 前端 app.js:114 规定 **401/403 = 页面过期，请重开 `freehand web` 打印的地址**。
于是：鉴权/CSRF 失败**必须** 403（GET 用纯文本、POST 用 `{"error","code":"forbidden"}` 且先关连接不读 body），
而一切业务失败**绝不能** 403 —— `ControlError` 统一 **409** `{"error","code":"refused","detail"}`，
workbench 用 `{"error","code":"workbench"}` + 自带 status，意外统一 500 + 固定文案 + `detail`。
再叠加"Bearer 与 ticket 二选一""ticket 只允许固定子路径""POST 必须精确 `application/json`（分号前）"三个细节，
任一走样都会表现为"页面总是说服务器重启了"。
