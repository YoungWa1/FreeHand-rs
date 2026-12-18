# 桌面端：Electron 壳 → Tauri v2 对接规格

> 决策已定：**桌面端改用 Tauri v2**，不再保留 Electron。本文只做一件事：把现有 `desktop/` 的每一项行为
> 拆成可逐条实现的功能清单，给出 Tauri v2 的对应实现、配置、缺口和踩坑点。后端 Rust 化是并行的另一份 spec，
> 本文假设后端最终提供与今天同形的 loopback HTTP + SSE 契约（`server.py:1129-1148`）。
>
> 源码基线：`E:\Agent\FreeHand`，`desktop/main.js` 492 行，`desktop/` 总计约 200KB
> （`package-lock.json` 除外）。所有行号以当前工作树为准。

---

## 0. 一句话现状

Electron 壳没有任何 agent 逻辑（`main.js:1-7` 开头注释即宣言）。它只做五件事：

1. spawn CLI `freehand web --background`，从 stdout 第一行 JSON 拿 `http://127.0.0.1:<port>/?token=<t>`（`main.js:91-112`）；
2. 用 `BrowserWindow` 加载那个 URL，页面就是 `src/freehand/web/` 原样（`main.js:196-273`）；
3. 通过 preload 补 16 个浏览器做不到的能力（文件夹对话框、菜单命令、通知卡、拖拽路径、缩略图、更新）；
4. 每分钟 ping 一次 `/api/ping`，连续两次失败就重启服务并 reload（`main.js:116-137`）；
5. electron-updater 自更新 + 一个自绘通知窗（`updates.js`、`notice.js`）。

**「它只是 web UI 的壳，直接访问 http://127.0.0.1:port」——这句基本成立，但不是零桥接**：有 16 个 preload 方法、
菜单到页面的 `command` 单向通道、`/api/ping`、`/api/shutdown`、`/api/workbench/state` 三个特殊端点，
以及一条「UI 偏好的本地写前日志」旁路（`recovery.js`）。这些全部要在 Tauri 侧重新落位。

---

## 1. 启动后端：精确契约

### 1.1 找可执行文件（`main.js:30-53`）

优先序，全部要求 `fs.accessSync(p, X_OK)`：

| 顺序 | 路径 | 条件 |
|---|---|---|
| 1 | `process.env.FREEHAND_BIN` | 无条件覆盖 |
| 2 | `../.venv/{Scripts,bin}/freehand[.exe]` | 仅 `!app.isPackaged` |
| 3 | `<resourcesPath>/freehand/freehand` | 打包态（`extraResources` 落点，`package.json:60-68`） |
| 4 | `state.json` 里用户手选的 `cli` | 「Choose CLI…」写入（`main.js:387-390`） |
| 5 | `$PATH` 各目录 + `~/.local/bin` + `/opt/homebrew/bin` + `/usr/local/bin` | 兜底 |

注意 Windows 分支只拼了扩展名（`main.js:33-34`），但第 3/4/5 步都用裸名 `freehand`——现有 Windows 支持是
「coming soon」（`README.md:33`），这段从未在 Windows 上验证过。

### 1.2 spawn 参数（`main.js:94`）

```js
spawn(bin, ["web", "--background"], {
  cwd: lastFolder(),                    // 上次选的文件夹，无则 os.homedir()
  stdio: ["ignore", "pipe", "pipe"],
});
```

- **没有环境变量注入**。CLI 自己读 `FREEHAND_HOME`（默认 `~/.freehand`）、`FREEHAND_WEB_IDLE_S`（默认 600s，
  `daemon.py:26`）、`FREEHAND_WEB_BUILD`（测试用，`daemon.py:36`）。桌面壳一个都没设。
- `cwd` 是产品行为：它决定「No project」时新会话的默认目录，并会随 `folder` 一起 `remember()`
  （`main.js:83-88`、`app.js:5581`）。
- stdout **只取第一行**（`main.js:103` `out.split("\n")[0]`），必须是
  `{"url": "...", "version": "...", "reused": bool, "stale": bool}`（`cli.py:761-767` → `daemon.py:76-121`）。
  壳只读 `url`，忽略 `reused`/`stale`。
- stderr 尾部 4000 字节保留作错误详情（`main.js:99`）。
- 校验：`protocol === "http:" && hostname === "127.0.0.1" && token 存在`（`main.js:104-105`），否则报
  `"The CLI returned an invalid local service address."`。

### 1.3 就绪探测

**没有轮询 ping**。判定标准是「进程退出 + stdout 第一行能解析出合法 URL」（`main.js:100-110`）。
`--background` 是客户端模式，它内部自己等 daemon 就绪（`daemon.py:108-113`，最多 45s，每 100ms 轮询 `web.json`），
所以壳只需要等子进程退出。外层 45s 定时器（`main.js:95-96`）与之对齐。

### 1.4 退出语义：**服务故意比 app 活得久**

- `before-quit` 只置 `app.isQuitting = true`，不杀服务（`main.js:315`）；`window-all-closed` → `app.quit()`（`main.js:316`）。
- 服务端空闲 600s 自行退出（`daemon.py:143-149`），离开时删 `web.json`（`daemon.py:162-164`）。
- 下一次启动：`daemon.ensure()` 先 ping `web.json`，build 相同就复用（`reused: true`），build 不同且 `busy`
  就继续用旧 build（`stale: true`），否则 `/api/shutdown` 后再起（`daemon.py:81-95`）。
  **build id = 包目录所有文件内容的 sha256 前 16 位，frozen 时改为可执行文件的 sha256**（`daemon.py:34-48`）——
  Rust 后端需要等价物（嵌 build 版本串或二进制 hash）。

### 1.5 心跳与崩溃恢复（`main.js:116-137`）

```
每 60s: GET {origin}/api/ping, Authorization: Bearer <token>, timeout 5s
失败计数 misses；misses >= 2 → misses = 0; restartService(false)
```

`restartService(stop, bin)`（`main.js:348-367`）是核心恢复逻辑：

1. 记下当前 hash（`win.webContents.getURL()` 的 `#sessionId`）；
2. 在页面里执行 `keepDraft(); saveDrafts(); document.body.inert = true; notice('Reconnecting…')`；
3. 若 `stop === true` 且已有地址：`POST /api/shutdown`，然后**固定 sleep 750ms**；
4. `address = await startServer(bin)`；更新 `allowedOrigin`；
5. `replayRecovery()`：把 `draft-recovery.json` 里的 UI 偏好 POST 到 `/api/workbench/state`，成功后 ack（`main.js:341-347`）；
6. `win.loadURL(address + hash)`；
7. finally：`document.body.inert = false`。

并发保护：模块级 `restarting` Promise，重入直接返回同一个（`main.js:349`、`363-366`）。

### 1.6 启动失败的人机回环（`main.js:368-395`）

`launchWithRecovery()` 是 `while (true)`：

- 失败弹 `dialog.showMessageBox`（**没有父窗口**），按钮：
  `["Retry", "Choose CLI…", "Open data folder", "Installation help", "Quit"]`，`defaultId: 0`, `cancelId: 4`；
- `Choose CLI…` → `showOpenDialog(openFile)` → `remember({ cli })`；
- `Open data folder` → `shell.openPath($FREEHAND_HOME || ~/.freehand)`；
- `Installation help` 弹 `curl -LsSf https://raw.githubusercontent.com/microsoft/FreeHand/main/install.sh | sh`（`main.js:21`）。

Tauri 侧这条链路**必须完整复刻**，它是首启失败时唯一的自救入口。

---

## 2. 窗口、菜单、单实例

### 2.1 主窗口（`main.js:196-273`）

| 项 | 值 | 行号 |
|---|---|---|
| 默认尺寸 | 1280×860，`minWidth 420` / `minHeight 480` | 200-203 |
| 位置 | `state.json: bounds`（`getNormalBounds()`，全屏时不记） | 198, 214 |
| 显示策略 | `show: false`，`ready-to-show` / `did-finish-load` / `did-fail-load` 三者先到先 show | 253-264 |
| 背景色 | 深色 `#0f0f11` / 浅色 `#ffffff`，取 `nativeTheme.shouldUseDarkColors` | 204 |
| macOS 边框 | `titleBarStyle: "hiddenInset"`（页面自己画顶边，红绿灯压在侧栏上） | 206 |
| 图标 | `build/icon.png`；mac 未打包时 Dock 换 `build/icon-mac.png`（824/1024 带安全边距） | 14-16, 318 |
| webPreferences | `preload.js`、`contextIsolation: true`、`nodeIntegration: false`、`sandbox: true` | 207-208 |

导航封锁（`main.js:221-233`）：

- `setWindowOpenHandler`：任何 `http(s)` 交给 `shell.openExternal`，一律 `{action:"deny"}`；
- `will-navigate`：目标 origin ≠ `allowedOrigin` 就 `preventDefault()` + 外开。
- `allowedOrigin` 每次换端口都更新（`main.js:26`、`197`、`359`）。

会话锚点：`did-navigate-in-page` 且 `isMainFrame` 时把 `url.hash` 写进 `state.json: session`（`main.js:266-271`），
重启后恢复（`main.js:376`）。

### 2.2 单实例（`main.js:310-316`）

```js
if (!app.requestSingleInstanceLock()) app.quit();
else app.on("second-instance", () => { restore(); focus(); });
```

SMOKE 模式例外：先把 `userData` 指到临时目录（`main.js:310`），否则冒烟测试会撞上正在运行的 app 的锁，
「静默通过」——这是一条很值得保留的测试纪律。

### 2.3 菜单（`main.js:150-194`）

| 菜单 | 项 | accelerator | 自定义键名 |
|---|---|---|---|
| (mac) appMenu | about / hide / hideOthers / unhide / quit，**Settings… 插在 about 之后** | `Mod+,` | `settings` |
| File | New Session | `Mod+N` | `new` |
| File | Open Folder… | **固定** `CmdOrCtrl+O` | — |
| File | Go Anywhere… | `Mod+K` | `switcher` |
| File | (非 mac) Settings… / Quit | | |
| Edit | undo/redo/cut/copy/paste/selectAll（role） | 系统默认 | — |
| Edit | Find… / Find Next / Find Previous | **固定** `CmdOrCtrl+F` / `G` / `Shift+G` | — |
| View | Files / Git / Terminal / Inbox(活动) / Service Health | `Alt+1..5` | `files`,`git`,`terminal`,`tasks`,`health` |
| View | Toggle Sidebar | `Mod+B` | `sidebar` |
| View | reload / toggleDevTools / resetZoom / zoomIn / zoomOut / togglefullscreen（role） | | |
| Window | `role: windowMenu` | | |
| Help | Service Health & Recovery；Check for Updates… | — | — |

快捷键自定义链路：

- `state.json: shortcuts`（`main.js:152-153`），`"Mod"` 运行时替换成 `"CmdOrCtrl"`；
- 渲染进程 `desktop.setShortcuts(keys)` → `ipcMain.handle("set-shortcuts")`（`main.js:457-468`）；
- 校验：key 必须在白名单 `{new,switcher,settings,sidebar,files,git,terminal,tasks,health,panel}`；
  值必须匹配 `/^(?:Mod\+)?(?:Alt\+)?(?:Shift\+)?[A-Z0-9,./;`=-]$/` 且必须含 `+`；
  **必须全局唯一**；黑名单 `Mod+Q/W/R/L/T/C/V/X/Z/A`；
- 通过后 `remember({ shortcuts })` 并 **`buildMenu()` 全量重建**。

`command` 通道语义（`main.js:139-141`，页面侧分发在 `app.js:5745-5764`）：

| name | value | 页面动作 |
|---|---|---|
| `new` | — | `clearSession()` |
| `settings` | — | `openSettings()` |
| `find` | — | `commandPalette()` |
| `findtext` / `findnext` / `findprev` | — | 打开/步进会话内查找 |
| `folder` | 路径字符串 | `addProject(value)` |
| `sidebar` | — | `toggleSide()` |
| `workbench` | `files`/`git`/`terminal`/`tasks`/`health` | `window.freehandWorkbench.open(value)` |
| `session` | 会话 id | 通知卡点击后 `openSession(id)` |

注意 `dialog.open` 时这套分发整体短路（`app.js:5747-5751`），只有 `settings` 例外。

### 2.4 状态持久化（`main.js:55-88`、`324`）

`app.getPath("userData")` 下两个文件：

- `state.json`：`{ folder, bounds: {x,y,width,height}, session: "#id", cli, shortcuts }`，写失败静默吞掉；
- `draft-recovery.json`：UI 偏好的写前日志，见 §5.2。

---

## 3. IPC 面：完整 channel 表

renderer → main（`preload.js:6-30` 暴露 `window.freehandDesktop`）：

| 方法 | channel | 类型 | 参数 | 返回 |
|---|---|---|---|---|
| — | — | 属性 | — | `process.platform`（`darwin`/`win32`/`linux`） |
| `pickFolder()` | `pick-folder` | invoke | — | `string \| null` |
| `lastFolder()` | `last-folder` | invoke | — | `string \| null` |
| `rememberFolder(f)` | `folder` | send | `string \| null` | — |
| `setShortcuts(keys)` | `set-shortcuts` | invoke | `{name: accel}` | — |
| `saveAs(name)` | `save-as` | invoke | `string` | `string \| null` |
| `restartService()` | `restart-service` | invoke | — | `{ok: true}` |
| `checkUpdates()` | `check-updates` | invoke | — | `{message: string}` |
| `saveUIState(changes)` | `save-ui-state` | invoke | 对象 | — |
| `ackUIState(changes)` | `ack-ui-state` | invoke | 对象 | — |
| `attention()` | `attention` | send | — | — |
| `focus()` | `focus` | send | — | — |
| `notify(t,b,id,look)` | `notify` | send | `string,string,string,{ok,dark,lang}` | — |
| `thumbnailFor(file)` | `file-thumbnail` | invoke | `File`→path | `data:image/png;base64,…` 或 `""` |
| `pathFor(file)` | —（本地 `webUtils`） | 同步 | `File` | `string` |
| `onCommand(cb)` | `command` | 接收 | `(name, value)` | — |

通知窗专用（`notice-preload.js:5-11`，`window.freehandNotice`）：

| 方法 | channel | 方向 |
|---|---|---|
| `onNotice(cb)` | `notice` | main → 窗口 |
| `onClear(cb)` | `clear` | main → 窗口 |
| `resize(h)` | `notice-resize` | 窗口 → main |
| `open(id)` | `notice-open` | 窗口 → main |
| `pointer(over)` | `notice-pointer` | 窗口 → main |

**信任模型（必须原样移植）**：每个 handler 先 `assertTrusted(event)`（`main.js:325-331`）——
`event.sender === win.webContents` 且 `new URL(senderFrame.url).origin === allowedOrigin`。
`save-ui-state` / `file-thumbnail` / `set-shortcuts` 都靠这一条拦住被注入的页面。Tauri 里等价物是
capability + `Webview` 校验（§6.2），但**不能只依赖 capability**，因为页面本身是远程 http。

渲染进程调用点（迁移时要逐个回归）：

| 调用 | 位置 |
|---|---|
| `desktop.platform` | `app.js:218`、`app.js:5304`（切 `.desktop.mac` 类） |
| `attention()` | `app.js:1785` |
| `notify(...)` | `app.js:1793-1795` |
| `focus()` | `app.js:1803` |
| `pathFor()` | `app.js:3616` |
| `thumbnailFor()` | `app.js:3645-3655` |
| `pickFolder()` / `rememberFolder()` / `lastFolder()` | `app.js:5581`、`app.js:5593`、`app.js:5786` |
| `onCommand()` | `app.js:5745` |
| `restartService()` | `app.js:5006-5017`、`workbench.js:2068-2073` |
| `checkUpdates()` | `workbench.js:2076-2077` |
| `saveAs()` | `workbench.js:139` |
| `setShortcuts()` | `workbench.js:18` |
| `saveUIState()` / `ackUIState()` | `state.js:25`、`state.js:59` |

---

## 4. 与 server 的通信：是壳，但有三条特例

页面 → 服务：**全是相对路径** `fetch("/api/…")` 与 `new EventSource(`/api/sessions/${id}/events`)`
（`app.js:3324`）。0.1.4 用 `Authorization: Bearer` 鉴权；`EventSource` 等不能设头的请求用
`GET /api/ticket` 发的 30 分钟、路径限定 ticket（`server.py:64, 251-276, 893-898`）。

壳 → 服务，只有三处，全部手写 fetch（`main.js:332-340`，`callService`）：

| 端点 | 方法 | 请求体 | 响应 | 用途 |
|---|---|---|---|---|
| `/api/ping` | GET | — | `{build, busy, version, …}` | 心跳；更新前查 `busy === false`（`updates.js:107-110`） |
| `/api/shutdown` | POST | `{}` | `{ok:true}`；busy 时 409 | 重启/安装前停机（`server.py:993-999`） |
| `/api/workbench/state` | POST | `{changes, client, seq}` | UI 偏好合并结果 | 崩溃恢复重放（`main.js:344`） |

`callService` 统一带 `Authorization: Bearer <token>` + `Content-Type: application/json`，超时 10s。

**结论**：Tauri 侧若让 webview 直接连 `http://127.0.0.1:port`（推荐，见 §6.3），这三条特例照抄即可；
若改成 `tauri://localhost` 加载静态资源，这三条会全部变成跨源请求（Origin 不同直接被
`server.py:671-687` 拒），改造面远大于收益。

安全模型三条（`server.py:7-13`）不能丢：只监听 127.0.0.1；每个请求要 token；`Host` 与 `Origin` 必须是自己的。
Rust 重写时这三条已经是硬需求，桌面端只是消费者。

---

## 5. 更新、通知、音效、恢复

### 5.1 更新（`updates.js`，`main.js:427-455`）

**发现与安装是两套机制**（文件头注释，`updates.js:1`）：

- 发现：**自己打 GitHub REST**，不走 electron-updater。`preview` 通道拉
  `https://api.github.com/repos/microsoft/FreeHand/releases?per_page=100`（含 prerelease）；
  `stable` 拉 `/releases/latest`（`updates.js:3-18`）。用 semver 过滤 `draft`、要求 tag 形如 `v<version>`、
  且 `semver.gt(version, current)`（`updates.js:20-28`）。
- 安装：electron-updater，初始化参数写死（`updates.js:73-86`）：
  `autoDownload=false`、`autoInstallOnAppQuit=false`、`allowPrerelease = channel==="preview"`、
  `channel="latest"`、**`allowDowngrade=false`（必须在设 channel 之后覆盖）**。
- feed：**generic provider 指向具体 tag 目录**，绕开 GitHub 的 stable-only `/latest` 重定向
  （`updates.js:146-147`）。
- 产物名硬编码（`updates.js:30-39`）：
  mac arm64 `Freehand-<v>-arm64.dmg` / x64 `Freehand-<v>.dmg`；linux deb/rpm/AppImage 三种；
  自更新用的 mac zip 名 `Freehand-<v>[-arm64]-mac.zip`（`updates.js:154-156`）。
- 校验：`updateInfo.files` 必须含期望文件名且 `sha512` 是字符串（`updates.js:158-160`）；
  mac 还要求 `freehandMacSigned === true`（`updates.js:150-151`）。
- 降级兜底：任何一步失败都转 `manual()`——弹窗给「下载安装包 / 打开 release 页」二选一（`updates.js:88-97`）。
  未签名 mac（`freehandMacSigned: false`，`package.json:92`）、rpm、解包版一律走 manual（`updates.js:136-141`）。
- 安装流程（`updates.js:99-130`）：二次确认 → `GET /api/ping` 要求 `busy === false` →（mac）先让原生
  updater 完成 `update-downloaded` 验证（`prepareMacInstall`，120s 超时，`updates.js:52-66`）→ `saveDrafts()`
  → `POST /api/shutdown` → `quitAndInstall(false, true)`；失败且已停机则 `recoverService()`。
- 触发时机：`!DEVELOPMENT && !SMOKE` 时启动后 **15s 检查一次**（`main.js:378`），菜单项随时可点。
  没有周期轮询（`README.md:152-154`）。

### 5.2 UI 偏好写前日志（`recovery.js` 全文）

- 允许的 key：`freehand.*` 或 `folded`/`next`/`noside`，长度 ≤200，值必须是对象（合并）或标量；
- 上限 96MB，写 `.tmp` 后 `rename`，`mode 0o600`（`recovery.js:9-15`）；
- `save` 合并、`ack` 按值比对逐条删除（`recovery.js:16-35`）；
- 触发方：`state.js:25` 每次镜像写都先落盘到 recovery；`state.js:54` POST 成功后 `ackUIState`
  （`state.js:59`）；`pagehide` 强制 flush（`state.js:112`）。

### 5.3 通知卡（`notice.js` + `notice.html` + `notice-sound.js`）

触发条件（`main.js:292-298` + `app.js:1783-1797`）：

1. 一轮回复结束（`ended()`）；
2. `view.notify === "system"`（设置项）；
3. 窗口 `document.hidden || !document.hasFocus()`；
4. 主进程 `!win.isFocused()`（双保险）。

自绘而非系统通知的原因写在 `notice.js:1-4`：macOS 不给无 Apple 团队签名的 app 发通知，且系统横幅是系统外观。

窗口规格（`notice.js:27-43`）：

```
384×320（卡片 344 宽，余量给阴影），位置=光标所在屏的 workArea 右上角 -6px
frame:false, transparent:true, backgroundColor:"#00000000", hasShadow:false
resizable/movable/minimizable/maximizable/fullscreenable: false
skipTaskbar:true, focusable:false, alwaysOnTop:true, acceptFirstMouse:true
macOS: type:"panel"，setVisibleOnAllWorkspaces(true,{visibleOnFullScreen:true, skipTransformProcessType:true})
setAlwaysOnTop(true, "floating")
setIgnoreMouseEvents(true, {forward: true})   // 无卡片处点击穿透，有卡片时先打开
autoplayPolicy: "no-user-gesture-required", backgroundThrottling: false
```

生命周期：`showInactive()` 从不抢焦点；页面报 `resize(0)` 就 `hide()`（`notice.js:58-64`）；
`focus` 事件时主进程 `notices.clear()`（`main.js:215-220`）。
卡片：最多 3 张（`notice.html:74` `MOST=3`），7s 自动消失（`LIFE=7000`），悬停暂停、离开后只留 3.5s
（`notice.html:97-109`），点卡片 `open(id)` → 主进程聚焦主窗并 `tell("session", id)`。
文案只有中英两套（`notice.html:77-80`）。

音效（`notice-sound.js`）：Web Audio 合成，10 种 chime，默认 `chord`（第 39 行），`ok=false` 时降八度、
音量 ×0.8（第 62-64 行）；400ms 内只响一次（`notice.html:130-139`）。

### 5.4 Dock/任务栏提醒（`main.js:302-306`、`215-220`）

`attention` → `unseenTurns += 1`；mac/iOS 有 dock 就 `app.dock.setBadge(String(unseenTurns))`，
否则 `win.flashFrame(true)`；窗口获焦清零。`notification` 未点击时徽标累积，点击后由 `focus` 清零。

---

## 6. Tauri v2 映射

### 6.1 逐项对照表

| Electron 现状 | 行号 | Tauri v2 实现 | 备注 |
|---|---|---|---|
| `spawn(bin, ["web","--background"])` | `main.js:94` | `tauri-plugin-shell` 的 `ShellExt::shell().command()` 或 `std::process::Command`（同二进制自 spawn，见 §6.3） | 见 §6.3 推荐 |
| stdout 首行 JSON + 45s 超时 | `main.js:91-112` | 自己写：`Command::output()` 在 async task 里加 `tokio::time::timeout` | 无现成插件 |
| `setInterval` 心跳 60s + 2 次失败 | `main.js:116-137` | `tokio::spawn` + `reqwest`/`hyper` | 也可用 `tauri-plugin-http`（Rust 侧 reqwest） |
| 主 `BrowserWindow` | `main.js:199-209` | `WebviewWindowBuilder` / `app.windows[]`，`WebviewUrl::External(url)` | `backgroundColor`、`minWidth/minHeight` 同名 |
| `titleBarStyle: "hiddenInset"` | `main.js:206` | macOS：`"titleBarStyle": "Overlay"` + `"hiddenTitle": true`；或 `"Transparent"` | 需要 `trafficLightPosition` 调位置，页面 `padding-left:84px`（`app.css:125`）已对齐 |
| `show:false` + `ready-to-show` | `main.js:253-264` | `"visible": false` + `window.once("tauri://webview-created")` / JS 侧 `getCurrentWindow().show()` | 页面 `did-finish-load` 用 `window.addEventListener('load')` 也行 |
| `setWindowOpenHandler` + `will-navigate` | `main.js:221-233` | `WebviewWindowBuilder::on_navigation(|url| bool)`；`window.open` → `tauri-plugin-opener` 的 `open_url` | Tauri 默认**不会**打开新窗口，必须显式接管否则链接点了没反应 |
| 菜单（`Menu.buildFromTemplate`） | `main.js:150-194` | `tauri::menu::{MenuBuilder, SubmenuBuilder, MenuItem, PredefinedMenuItem}`；`app.set_menu()` | mac 应用菜单首项放 `Settings…`；`PredefinedMenuItem::quit/copy/…` 对应 role |
| 菜单 accelerator + 运行时换键 | `main.js:152-153`, `457-468` | `MenuItem::with_id(app, id, label, enabled, Some(accel))`；改键后重建整个 Menu 再 `app.set_menu()` | Tauri 没有「改某个 item 的 accelerator」，只能重建——正好对上现有 `buildMenu()` |
| 菜单 → 页面 `command` | `main.js:139-141` | `window.emit("command", payload)` / `app.emit_to("main", …)`，JS `listen("command")` | 迁移后 `app.js:5745` 的 switch 不变 |
| 单实例锁 | `main.js:310-314` | **`tauri-plugin-single-instance`**，回调里 `get_webview_window("main").set_focus()` | 插件必须在其它插件之前注册（官方要求） |
| 窗口位置/尺寸持久化 | `main.js:198`, `214` | **`tauri-plugin-window-state`**（`StateFlags::POSITION|SIZE|MAXIMIZED`） | 但它写自己的文件；若要和 `folder`/`session` 同放 `state.json`，自己 serde 更省事 |
| `state.json`（folder/session/cli/shortcuts） | `main.js:55-88` | `app.path().app_config_dir()` + `serde_json`，文件名保持 `state.json` | 目录不同：Electron 是 `%APPDATA%/Freehand`，Tauri 是 `identifier` 目录，**老用户状态不会自动迁移**，要写一次性迁移（读旧 `userData` 路径） |
| 文件夹选择 | `main.js:143-148` | **`tauri-plugin-dialog`**：`app.dialog().file().blocking_pick_folder()` | 返回 `FilePath`，`.into_path()` |
| 另存为 | `main.js:409-413` | `tauri-plugin-dialog` 的 `blocking_save_file()` + `set_file_name()` | |
| 外部链接 | `main.js:223`, `231` | **`tauri-plugin-opener`** 的 `open_url` / JS `openUrl` | |
| 拖拽文件路径 `webUtils.getPathForFile` | `preload.js:22` | **没有等价物**。`dragDropEnabled: true` 时监听 `onDragDropEvent`（`tauri://drag-drop` 给 `Vec<PathBuf>`）；HTML5 `drop` 事件会被吞 | 见 §7 坑 2 |
| 系统缩略图 `nativeImage.createThumbnailFromPath` | `main.js:396-408` | **没有等价物**。macOS `QLThumbnailGenerator`、Windows `IShellItemImageFactory`（`windows` crate）、Linux 放弃 | 建议：Linux 返回 `""`，页面已能接受（`app.js:3648` 只在有 `data:image/png` 时用） |
| 系统通知 | — | **`tauri-plugin-notification`**（本仓库现状不用它，见 §5.3） | 若改用它，macOS 必须签名 + 有效 bundle identifier 才投递 |
| 自绘通知窗 | `notice.js` | 第二个 `WebviewWindow`（`WebviewUrl::App("notice.html")`）+ `"transparent": true`, `"decorations": false`, `"alwaysOnTop": true`, `"focus": false`, `"skipTaskbar": true` | `set_ignore_cursor_events(true)` 有对应；`acceptFirstMouse` 无对应 |
| 通知音 `AudioContext` | `notice-sound.js` | 同上（WKWebView 默认要求用户手势，见 §7 坑 3），或 Rust 侧 `rodio` 播放 | |
| Dock 徽标 | `main.js:305` | `app.set_badge_count(Some(n))`（macOS/Linux） | Windows 无等价，用 `taskbar` 进度或托盘 |
| `flashFrame(true)` | `main.js:305` | 无直接等价：Windows `FlashWindowEx`、Linux urgency hint，需 `windows`/`gtk` 调用，或干脆不做 | |
| 剪贴板 | 页面原生 `paste` 事件 | 若需程序化读图：**`tauri-plugin-clipboard-manager`**（支持 image） | 现状依赖 paste 事件，先不动 |
| 托盘 | 无 | `TrayIconBuilder`（**不要主动加**，现状没有托盘，加了会改变退出语义） | |
| 全局快捷键 | 无 | `tauri-plugin-global-shortcut`（**不要用**，现状是应用内菜单快捷键，全局注册会抢键） | |
| `npm run smoke` | `package.json:12`, `main.js:234-252` | 保留：`FREEHAND_DESKTOP_SMOKE=1` 时加载完成后 `executeJavaScript` 取同一个 report 对象并 `exit(0/1)` | Tauri 用 `webview.eval()` + `app.exit(code)`；report 里的 `bridge: typeof window.freehandDesktop?.pickFolder` 仍是有效断言 |

### 6.2 权限与 IPC

Tauri v2 的 IPC 面不是 channel 名，而是 **capability + 命令名**。要点：

- `src-tauri/capabilities/default.json` 里逐条列权限：`"core:default"`, `"dialog:allow-open"`, `"dialog:allow-save"`,
  `"opener:allow-open-url"`, `"updater:default"`, `"window-state:default"`, 以及自定义命令
  （`desktop:allow-pick-folder` 之类，或直接 `"core:default"` + 自定义 `#[tauri::command]`）。
- **主窗口加载的是远程 http URL**，必须显式授权远程域：
  ```json
  { "identifier": "main", "windows": ["main"],
    "remote": { "urls": ["http://127.0.0.1:*"] },
    "permissions": ["core:default", "dialog:allow-open", "core:window:allow-show", "..."] }
  ```
  没有 `remote` 这一条，`window.__TAURI__` 在远程页面里不存在，`invoke` 全部失败。
- 现有 `trusted(event)`（`main.js:325-331`）的等价物：自定义命令里校验 `webview.label()` 与
  `app.config()` 里记录的当前 daemon origin。**Tauri 不提供 origin 级校验**，这段必须自己写，
  否则任何被导航到的页面都能调 `pick-folder`。

### 6.3 后端集成：三个选项与推荐

| 方案 | 形态 | 保留「关窗后 turn 继续跑」 | 前端改动 | 端口冲突 |
|---|---|---|---|---|
| **A. 进程内 axum** | Tauri 主进程 `tokio::spawn` 起 axum，绑 `127.0.0.1:0` | ❌ app 退出即死 | 0（webview 指 `WebviewUrl::External`） | 无（随机端口）；但第二实例会各起一份，会话文件并发冲突 |
| **B. sidecar daemon** | 独立 bin `freehandd`，Tauri 只当客户端 spawn/连接它 | ✅ | 0 | 无（`0` 端口 + `web.json` 发现 + 文件锁） |
| C. `frontendDist` 静态 + 绝对 URL API | webview 加载 `tauri://localhost`，fetch 打 `http://127.0.0.1:port` | 取决于后端 | **大**：所有相对 `fetch`/`EventSource` 要加基址，ticket/Bearer 与同源策略都会失效，需要 CORS 与基址改写 | 同 A |

**推荐 B**，理由按重要性排序：

1. **产品语义已经是「服务比 app 活得久」**，且有用户可见文案（`README.md:9-12`、`main.js:1-7`）。agent 一轮可能跑
   几分钟到几十分钟，关窗杀进程是明显退化。B 是唯一零语义损失的方案。
2. **B 几乎是 `daemon.py` 的逐行平移**：`ensure()` ↔ ping `web.json` / build 比对 / shutdown 旧实例 /
   `Popen(..., start_new_session=True)` / 45s 轮询就绪（`daemon.py:76-121`）；
   `serve()` ↔ `make_server(cwd, 0)` + 写 `web.json`（0600，atomic rename）+ 空闲看门狗 + SIGTERM 优雅退出
   （`daemon.py:124-165`）。Rust 侧对应 `tokio` + `axum` + `libc::setsid`（unix）/ `CREATE_NEW_PROCESS_GROUP`（win）。
3. **端口冲突天然归零**：daemon `bind(0)` 让内核分配，唯一事实来源是 `web.json`。Tauri 侧**永远不要**
   假设端口，只读 `web.json` 并 ping 校验 token。
4. **单实例双保险**：Tauri `single-instance` 插件防第二个窗口；daemon 侧再用 `web.json` + pid 存活检查
   （`kill(pid,0)` / `OpenProcess`）或排他文件锁防第二个 daemon。
5. 顺带保留 CLI 能力：用户仍可 `freehandd` 起服务、浏览器开同一个页面。

**实现建议：一个 workspace，两个 bin**

```
freehand-rs/
  crates/freehand-core     # 会话/agent/HTTP+SSE（= server.py + control.py）
  crates/freehandd         # bin: freehandd [--daemon|--background]  （= cli.py cmd_web + daemon.py）
  crates/freehand-desktop  # bin: Tauri app（= desktop/main.js）
  src-tauri/               # 若用官方脚手架布局
```

Tauri 打包用 `bundle.externalBin: ["binaries/freehandd"]`，运行时
`app.path().resource_dir().join("freehandd")`（实际是 `externalBin` 的 `-<target-triple>` 后缀解析，交给
`tauri-plugin-shell` 的 `sidecar()` 处理），spawn 参数与今天完全一致：`["web", "--background"]`。
**注意 `externalBin` 要求文件名带 target triple**（`freehandd-x86_64-apple-darwin`），CI 里要按 matrix 重命名。

若团队决定接受「退出即停」，选 A，把 §1.5 的 `restartService` 简化为「重启 axum 任务 + reload」；
但需同时在退出前跑一次 `saveDrafts`，否则未发送的输入会丢。

### 6.4 前端资源怎么放

推荐：**主窗口 `WebviewUrl::External("http://127.0.0.1:<port>/?token=…")`**，页面由 Rust 后端 serve
（`STATIC` 表，`server.py:42-48` 把 `web/` 目录在启动时读进内存）。好处：

- `web/` 5800 行 JS 一行不改；
- 相对 `fetch`/`EventSource` 天然同源，Bearer/ticket 鉴权、CSP（`server.py:745-750`）、`frame-src` 全部照旧；
- `localStorage` 的 origin 是 `127.0.0.1:<port>`——**换端口就换存储**，这与今天 Electron 行为完全一致，
  而现有代码已经用「服务端镜像 + recovery 日志」补偿（`state.js`），不是新问题；
- `tauri.conf.json` 里 `build.frontendDist` 仍要指一个目录（Tauri 要求存在），放一个占位 `index.html`，
  或用它承载 `notice.html`（见下）。

**通知窗**用 `WebviewUrl::App("notice.html")`：它是本地资源、独立 origin、不需要 token，也不需要访问后端。
`notice.html` 静态依赖 `build/icon.png` 与 `notice-sound.js`（`notice.html:71`、`151`），把
`desktop/build/` 与 `desktop/notice*` 一起放 `frontendDist` 根目录即可，路径 `<img src="build/icon.png">` 不改。

`window.freehandDesktop` 怎么给远程页面：两条路

1. **`initialization_script` + `with_global_tauri`**：需 `capabilities` 的 `remote.urls`（§6.2）。
2. **后端注入 bridge 脚本（推荐）**：Rust 后端在 serve `/` 时，或额外提供 `/desktop-bridge.js`，输出一个
   与 `preload.js:6-30` 完全同名的 `window.freehandDesktop`，内部用 `fetch('/api/desktop/…')` 调后端，
   后端再调 Tauri API。这样**连 remote capability 都不需要**，且 daemon 单独运行时该 bridge 自动退化
   （`pickFolder` 返回 `null`，正好走 `app.js:5593-5595` 已有的「输入路径」回退分支）。
   代价：桥在网页里可被同源脚本调用（本来 preload 也是页面内全局，风险等级相同），需后端对
   `/api/desktop/*` 加 `changing=true` 的同源校验（已有 `server.py:671-687` 可复用）。

### 6.5 自动更新：electron-updater → tauri-plugin-updater

现状 vs Tauri 的根本差异：**Tauri 强制签名，不可关闭**，且没有「发现」与「安装」分离的两段式——
`check()` 直接对比 `latest.json` 的 `version`。现有 `updates.js` 里那套「自己打 GitHub API 找 preview 版本」
的能力，Tauri 侧需要：把 `latest.json` 放在**每个 release 的资产里**，端点写
`https://github.com/microsoft/FreeHand/releases/latest/download/latest.json` 时只覆盖 stable；
preview 通道要么自建静态 JSON（每次发布覆盖一个固定 URL），要么保留一段「发现」代码、发现后
`updater.endpoints = [那个 tag 的 latest.json]` 再 check（最简单，等于 `updates.js:146-147` 的 setFeedURL）。

配置：

```json
{
  "bundle": { "createUpdaterArtifacts": true },
  "plugins": {
    "updater": {
      "pubkey": "<tauri signer 公钥原文，不是路径>",
      "endpoints": ["https://github.com/microsoft/FreeHand/releases/latest/download/latest.json"],
      "windows": { "installMode": "passive" }
    }
  }
}
```

密钥：`npm run tauri signer generate -- -w ~/.tauri/freehand.key`，公钥进 `tauri.conf.json`，
私钥进 CI secret `TAURI_SIGNING_PRIVATE_KEY`（+ `TAURI_SIGNING_PRIVATE_KEY_PASSWORD`）。
**这套 minisign 密钥与现有 electron-updater/Squirrel 的签名毫无关系**，且一旦丢失，已安装用户再也无法
收到更新——比 Electron 那套更硬。

产物与 `latest.json` 结构（与现有 `latest-mac.yml`/`latest-linux.yml` 一一对应）：

```json
{
  "version": "0.2.0",
  "notes": "Desktop preview build. Verify installation and upgrades on each target before publishing.",
  "pub_date": "2026-03-01T00:00:00Z",
  "platforms": {
    "darwin-aarch64": { "signature": "<Freehand.app.tar.gz.sig 内容>",
                        "url": "https://github.com/microsoft/FreeHand/releases/download/v0.2.0/Freehand_aarch64.app.tar.gz" },
    "darwin-x86_64":  { "signature": "…", "url": "…" },
    "linux-x86_64":   { "signature": "…", "url": "…AppImage.tar.gz" },
    "windows-x86_64": { "signature": "…", "url": "…-setup.exe" }
  }
}
```

平台 key 是 `{os}-{arch}`：`darwin`/`linux`/`windows` × `aarch64`/`x86_64`。
**注意不是 target triple**（`updates.js:30-39` 里那套文件名规则要整体重写成这一张表）。

CI 变更（对 `desktop-release.yml` 的结构影响）：

- 三个 matrix job 各跑 `tauri-apps/tauri-action`，但**不要**让每个 job 各自 `includeUpdaterJson`——
  它们会互相覆盖同一个 `latest.json`。沿用现有做法：每个 job 只上传产物 + `.sig`，
  由单独 publish job 合并。现有 `scripts/release-updates.js` 的 `merge()`（校验 `files[].sha512`、
  `blockmap`、生成 `SHA256SUMS-desktop.txt`，第 32-87 行）**大部分逻辑要重写而不是删除**：
  yml → json，`sha512` 字段 → `.sig` 文件内容，`blockmap` 不再存在。
- `publish()` 的「拒绝覆盖已存在 release / tag 指向其他 commit」检查（第 89-132 行）**原样保留**，
  这是防呆的核心。
- 现有 `freehandUpdateChannel` / `freehandMacSigned` 两个自定义字段（`release-updates.js:75-76`）在 Tauri 侧
  没有消费者；通道改为「端点不同」，签名状态由「是否有 `.sig` 且能被公钥验证」隐含。若仍要防止
  未签名 mac 自更新，靠 `latest.json` 里干脆不写 `darwin-*` 条目。

### 6.6 跨平台

| | Windows | macOS | Linux |
|---|---|---|---|
| webview | WebView2（Chromium） | WKWebView（Safari） | WebKitGTK 4.1 |
| 运行库 | Evergreen Runtime（Win11 内置；NSIS 可配 `webviewInstallMode`） | 系统自带 | `libwebkit2gtk-4.1-0`、`libgtk-3-0` |
| 安装包 | NSIS（updater 用它）/ MSI | `.app` + `.dmg` + `.app.tar.gz`(updater) | `.AppImage` / `.deb` / `.rpm` |
| 签名 | 可选 Authenticode（SmartScreen） | **必须** Developer ID + notarization，否则 Gatekeeper 拒绝 | 无 |
| 自更新 | NSIS 可原地升级 | `.app.tar.gz` 原地替换，要求同一签名身份 | 仅 AppImage 可原地；deb/rpm 走 manual |
| 现状 | 「coming soon」（`README.md:33`） | 唯一有签名的目标（`entitlements.mac.plist` 只有 `allow-jit`） | x64 三格式（`package.json:50-59`） |

macOS 签名/公证在 Tauri 侧的变量：`APPLE_CERTIFICATE`（base64 p12）、`APPLE_CERTIFICATE_PASSWORD`、
`APPLE_SIGNING_IDENTITY`、`APPLE_ID` + `APPLE_PASSWORD` + `APPLE_TEAM_ID`（或 App Store Connect API key
`APPLE_API_KEY`/`APPLE_API_ISSUER`/`APPLE_API_KEY_PATH`）。现有 workflow 已经用 App Store Connect key
（`desktop-release.yml:81-89`），可以直接换成 Tauri 的变量名。
**entitlements 变化**：Electron 的 `com.apple.security.cs.allow-jit` 是给 V8 的，WKWebView 不需要；
Tauri 默认 entitlements 为空即可，但若启用 hardened runtime 且用到 JIT 的 JS 引擎特性，仍保留这一条最安全。

Linux 的 webview 兼容性要在 spec 里写死验收项：`app.css` 用了 `:has()`（第 135-136 行）与
`overflow: clip`（`notice.html:24`），需要 WebKitGTK ≥ 2.40 / 2.36；Ubuntu 22.04 自带 2.36 会坏。
`-webkit-app-region: drag`（`app.css:126-128`）在 WebView2 与 WebKitGTK 上**不生效**，见 §7 坑 1。
AppImage 在无 FUSE 的发行版上需要 `--appimage-extract-and-run`。

---

## 7. 实施清单（按依赖顺序）

**阶段 1：骨架（可跑起来看页面）**
1. `crates/freehand-desktop`：`tauri.conf.json`（`identifier: "com.microsoft.freehand"`、`productName: "Freehand"`、
   `app.windows[0]` 1280×860、min 420×480、`visible:false`、`titleBarStyle: "Overlay"`(macOS)、
   `backgroundColor`）。
2. 启动器：读/建 `web.json` → spawn `freehandd web --background` → 解析首行 JSON → 校验
   `http://127.0.0.1` + token → `WebviewUrl::External`。
3. 失败回环：五按钮对话框（`main.js:382-393` 逐字对齐按钮顺序与语义）。
4. `state.json` 读写（含从旧 Electron `userData` 目录一次性迁移 `folder/bounds/session/shortcuts`）。

**阶段 2：桌面能力**
5. 菜单全套 + 快捷键重建（§2.3 表逐项）。
6. `command` 事件通道（`emit_to` + `listen`），页面 `app.js:5745` 不动。
7. `window.freehandDesktop` bridge（§6.4 方案 2），方法名/返回类型与 `preload.js` 完全一致。
8. 通知窗（`notice.html` 原样复用）+ `attention` 徽标。
9. 单实例、窗口状态、导航封锁、外部链接。

**阶段 3：更新与打包**
10. updater 插件 + `createUpdaterArtifacts` + minisign 密钥管理。
11. `scripts/release-updates` 的 Tauri 版：`latest.json` 合并 + 校验 + 拒绝覆盖。
12. `desktop-release.yml` 改 matrix（加 `windows-latest`）+ 公证 + 产物收集。
13. smoke 测试移植（report 对象断言不变）。

**阶段 4：缺口收尾**
14. 拖拽路径（`onDragDropEvent`）+ `attach()` 的 path 分支（`app.js:3630-3662`）。
15. 缩略图：macOS/Windows 原生实现，Linux 返回 `""`。
16. 通知音：确认 WKWebView 手势策略，不行就 Rust 播放。

---

## 8. 最容易踩的 3 个坑（Tauri 路线专属）

### 坑 1：窗口拖拽区静默失效（macOS 顶栏吞掉，Windows 不能拖）

`app.css:125-136` 用 `-webkit-app-region: drag` 实现「页面顶部拖窗」，配 `hiddenInset` 让红绿灯压在侧栏上。
这个属性是 Electron/Chromium 的私有行为：**WebView2 不认，WebKitGTK 不认，WKWebView 只部分认**。
现象是「mac 上顶部还能拖、Windows 上完全不能拖、且 `#head` 里的按钮点击可能被当成拖拽起始」。
必须改成 Tauri 的 `data-tauri-drag-region` 属性（只对带该属性的元素生效，且会自动 `no-drag` 子元素），
或 Rust 侧在 `pointerdown` 时调 `window.start_dragging()`。改动点是 HTML/CSS 而非 Rust，但影响
`app.css` 里 `#head, #drawer > header` 两条规则和 `.drag` 那个 264×40 的透明块（`app.css:126`），
需要重新核对红绿灯避让（`padding-left: 84px`）。

### 坑 2：文件拖拽——HTML5 `drop` 被 Tauri 吞掉，而页面靠 `webUtils.getPathForFile` 拿路径

`app.js:3636` 的 `pathOf(file)` 依赖 Electron 的 `webUtils.getPathForFile`（`preload.js:22`）。
Tauri 的 `dragDropEnabled` 默认为 `true`，此时**HTML5 的 `dragover/drop` 事件不会到达页面**，
取而代之的是 Rust 侧 `onDragDropEvent` 给出 `Vec<PathBuf>`；而 WebView 里**没有 API 能从一个 `File`
对象反推磁盘路径**。所以：

- 不能简单设 `dragDropEnabled: false` —— 那样 HTML5 drop 恢复，但 `pathOf` 永远返回 `""`，
  非图片/非文本附件会全部落到「Requires a local file path」错误分支（`app.js:3658-3661`）；
- 正解是保留 `dragDropEnabled: true`，在 Rust 侧接 `DragDropEvent::Drop { paths, position }`，
  把 paths + 落点坐标 emit 给页面，页面在落点位置查找 `document.elementFromPoint` 判断落在输入框还是
  附件区，再走 `attach(paths, /*asPaths*/ …)`。这需要在 `attach()` 上加一个「字符串路径数组」的入口，
  是**唯一必须改前端 JS 的地方**，且要覆盖三个触发点：拖拽、`<input type="file">`（`#file`，
  `index.html:131`）、以及点击附件按钮后的选择。

### 坑 3：通知卡听不见声音 + 跟不上焦点（WKWebView 的 autoplay 与 `focusable:false`）

`notice.js:34` 显式设了 `autoplayPolicy: "no-user-gesture-required"`，这是 Electron 给 Chromium 的开关。
WKWebView 默认 `mediaTypesRequiringUserActionForPlayback` 包含 audio，Tauri **不暴露**这个配置，
所以冷启动后的第一声 chime 会被静默拒绝（`notice.html:135-138` 的 `catch` 只会吞掉异常，用户什么也听不到）。
两个可选解：(a) 在 Rust 侧用 `rodio`/`kira` 播放同样的合成音（`notice-sound.js` 的 VOICES/CHIMES 表
可以照搬为数据），(b) 首次播放前先 `audio.resume()` 并把音频播放在主窗口的初始化脚本里预热一次
（不可靠，取决于系统）。推荐 (a)——顺带解决 Linux 上 WebKitGTK 的 GStreamer 依赖问题。

同一处还有第二个隐患：通知窗 `focusable: false` + `alwaysOnTop` 在 Windows 上是 `WS_EX_NOACTIVATE | HWND_TOPMOST`，
点击卡片后窗口不会自己让出焦点；现有实现靠主进程 `onOpen` 显式 `win.focus()`（`main.js:285-291`），
Tauri 侧要同样处理，否则点击卡片「打开了会话但窗口不置前」，在 macOS 上尤其明显。

---

## 9. 摘要与推荐（约 200 字）

现有 Electron 壳（492 行 `main.js` + 4 个辅助脚本）本质是「spawn CLI 拿带 token 的 loopback URL + BrowserWindow
加载它 + 16 个 preload 桥 + 菜单/通知/更新」。迁移到 Tauri v2 时，窗口、菜单、单实例、窗口状态、对话框、
外部链接都有成熟插件一一对应；真正需要自己写的是**进程守护（心跳 + 两次失败重启 + 崩溃回环）、
自绘通知卡第二窗口、缩略图、拖拽路径**，以及把 electron-updater 的两段式更新重做成
`tauri-plugin-updater` + `latest.json`（签到 minisign，产物与 CI 合并逻辑要重写）。**推荐后端做成独立
`freehandd` sidecar（Tauri 只当客户端），而不是进程内 axum**——这是唯一保住「关窗不中断 turn」语义
且天然规避端口冲突的方案，且几乎是 `daemon.py` 的逐行平移。前端零改动的前提是窗口仍加载
`http://127.0.0.1:<port>`；改用 `frontendDist` 静态资源会让所有相对 `fetch`/SSE 与 Bearer/ticket 鉴权失效，不建议。

**推荐路线：B（sidecar daemon + `WebviewUrl::External` + 后端注入 `window.freehandDesktop` bridge）**。
最易踩坑三点：窗口拖拽区（`-webkit-app-region` 在 WebView2/GTK 失效）、文件拖拽路径
（Tauri 吞 HTML5 drop 且无 `getPathForFile` 等价物，是唯一必须改前端的地方）、
通知音与焦点（WKWebView autoplay 拒绝 + `focusable:false` 窗口不自动让焦）。

---

## 附：本次未覆盖但需并行确认项

- `src/freehand/web/` 里 `terminal.js`/`panels.js` 是否有依赖 Electron 特有能力的暗路径（已 grep
  `freehandDesktop` 只有 5 处命中：`app.js:84,5006,5015`、`state.js:25,59`，`desktop.` 共 32 处，
  无 `process`/`require` 直用）。
- `bundle_entry.py` 的 `__terminal__` 分支（`desktop/bundle_entry.py:4-6`）说明打包产物还要能当
  terminal 子进程入口用——Rust 后端若接管终端 spawning，需要提供等价的 `freehandd __terminal__` 子命令，
  否则 `terminal.js` 的内置终端会失效。**这是本次调研新发现的口径，建议在 backend spec 里落实。**
- `build/icons.json` 是图标一致性测试的哈希清单（`scripts/render-icons.py:37-41`），Tauri 的
  `bundle.icon` 需要 32/128/128@2x/icon.icns/icon.ico，现有只有 1024 PNG 两张，要补生成。

---

## 附录：已拍板决策（需求方）

1. **文件拖拽：不改 `app.js`。** 采用新增 shim 层桥接：shim 监听 Tauri 的 onDragDropEvent，把 Vec<PathBuf> 注入成原前端期望的 File/DataTransfer 形状。若上游自身改了拖拽实现，本实现跟随上游并删除 shim。原文档中「必须改前端 JS」的结论作废。
2. **桌面端跟随上游，不偏离原项目。** 任何为了 Tauri 而改造 web/ 的方案一律否决；适配只允许发生在 Tauri 壳与 shim 层。
3. **后端为独立 sidecar `freehandd`**，窗口加载 http://127.0.0.1:<port>/?token=…，保「关窗不中断 turn」。
4. **Windows 原生支持**：Tauri 打包产物需在 Windows 原生可用（不再经 WSL2）。


