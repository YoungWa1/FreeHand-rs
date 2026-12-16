# 桌面端实现手册：Tauri v2 原样复刻 Electron 壳

> 本文是 `docs/03-interfaces-desktop-tauri.md`（下称「迁移文档」）的**实施补充**，不重复其现状描述与映射表。
> 只回答两件事：**怎么照原样写**、**怎么证明写对了**。
>
> 行号基于 `E:\Agent\FreeHand` 当前工作树；`desktop/main.js` 492 行、`preload.js` 30 行、`notice.js` 85 行、
> `notice.html` 180 行、`notice-sound.js` 72 行、`updates.js` 186 行、`recovery.js` 36 行、
> `scripts/release-updates.js` 144 行、`bundle_entry.py` 42 行。
>
> 标注 **⚠spike** 的项是 Tauri v2 API 名/行为无法离线确认、必须在第 1 天用最小工程实测的。其余结论都有源码行号为据。

---

## 0. 三条硬口径（写代码前先钉死）

1. **主窗口只加载 `http://127.0.0.1:<port>/?token=<t>`**，`frontendDist` 仅用于承载 `notice.html` 及其静态依赖
   （迁移文档 §6.4 已论证；本文的差异是：`app.windows` 必须为空，窗口在 `setup()` 里运行时创建，见 §1.4）。
2. **壳不产生 agent 逻辑**（`main.js:1-7` 是宣言）。任何「顺手改 web/」的念头都要回到 shim 层。
3. **退出语义：服务比 app 活得久**（`main.js:315`）——`before-quit` 只置标志，不杀 sidecar。Tauri 侧对应
   `RunEvent::ExitRequested` 里**不做**任何 kill；daemon 自己空闲 600s 退（迁移文档 §1.4）。

---

## 1. 实现蓝图（Tauri v2）

### 1.1 工程结构

```
freehand-rs/
  Cargo.toml                       # workspace
  crates/freehand-core/            # 会话/agent/HTTP+SSE（= server.py + control.py）
  crates/freehandd/                # bin freehandd（= cli.py cmd_web + daemon.py + __terminal__ 分派）
  crates/freehand-desktop/         # bin freehand-desktop（= desktop/main.js 全部行为）
    tauri.conf.json
    capabilities/default.json
    binaries/freehandd-<target-triple>[.exe]    # externalBin 落点，见 §1.3
    ui-shell/                      # frontendDist：占位 index.html + notice.html + notice-sound.js + build/icon.png
    src/main.rs                    # Builder、插件注册顺序、单实例
    src/startup.rs                 # find → spawn → 首行 JSON → 校验 → 失败回环（§1.3/§1.2）
    src/watch.rs                   # 60s 心跳 + 2 次失败重启（main.js:116-137）
    src/desktop_state.rs           # state.json 读写 + 旧路径迁移（§1.6）
    src/recovery.rs                # draft-recovery.json 写前日志（recovery.js 全文）
    src/ipc/                       # 9 invoke + 4 send + pathFor/onCommand（§2）
    src/menu.rs                    # 菜单 + 快捷键重建（main.js:150-194, 457-468）
    src/notice.rs                  # 第二窗口 + 置前 + 徽标（main.js:284-306, notice.js）
    src/updates.rs                 # 两段式更新（§4）
    src/thumbs.rs                  # 系统缩略图（main.js:396-408）
  crates/freehand-desktop/bridge/  # 注入页面的 shim：freehandDesktop + 拖拽 + 拖窗 + hash（§3）
```

**为什么 `binaries/` 放在 `freehand-desktop/` 下**：`bundle.externalBin` 的路径相对 `tauri.conf.json` 解析，
且**文件名必须带 target triple**（迁移文档 §6.3 已述，此处只强调落点）。

### 1.2 启动时序（逐行对齐 `main.js:317-321`、`368-395`）

```
main() 前置（同步）：
  1. 解析 --smoke / --shot / 环境变量（对齐 SMOKE main.js:18、DOCK 图标 main.js:318）
  2. ⚠spike 单实例插件**必须第一个注册**（迁移文档 §6.1）
  3. Builder::default().plugin(single_instance).plugin(dialog).plugin(opener)
        .plugin(window_state).plugin(shell).plugin(updater)
        .setup(|app| { build_menu(app); create_hidden_main_window(app); spawn(launch_with_recovery(app)); })
        .build().run(|_app, event| match event {
            RunEvent::ExitRequested { .. } => { /* 什么都不杀：main.js:315 */ }
            _ => {} })
```

- `setup` **不能 await**：先建一个隐藏主窗口（`WebviewUrl::External("about:blank")`），否则「零窗口」在
  Windows/Linux 上会触发退出；等 URL 拿到后 `webview.navigate(address)`。这是对 `main.js:317-321` 中
  `whenReady().then(async …)` 唯一的结构性改写，语义等价。
- `launch_with_recovery` 是 `while true`（`main.js:370`）：`find_freehand()` → `start_server()` →
  `replay_recovery()` → 导航 + show → `keep_server()` → `if !DEV && !SMOKE { sleep(15s); check_updates() }`
  （`main.js:374-378`）。失败走 §1.3.5 的对话框再回到循环头。
- 菜单在 `setup` 里**同步**建（`main.js:319` 在 `launchWithRecovery()` 之前），因为它不依赖服务地址。

### 1.3 sidecar `freehandd`：打包与启动（对齐 `main.js:30-53`、`90-112`）

#### 1.3.1 打包

- `tauri.conf.json`：`"bundle": { "externalBin": ["binaries/freehandd"], "createUpdaterArtifacts": true }`。
- CI 里按 matrix 生成 `binaries/freehandd-x86_64-apple-darwin` / `-aarch64-apple-darwin` /
  `-x86_64-unknown-linux-gnu` / `-x86_64-pc-windows-msvc.exe`。
- **不要**用 `resource_dir()` 去找它：`externalBin` 落在**可执行文件同级目录**
  （macOS `Freehand.app/Contents/MacOS/freehandd`，Windows/Linux 与主程序同目录），
  而 `resource_dir()` 在 macOS 是 `Contents/Resources`。用 `shell().sidecar("freehandd")` 让插件解析 triple 后缀；
  若要自己 spawn，则用 `std::env::current_exe()?.parent()`。

#### 1.3.2 找二进制（`main.js:30-53` 的五级优先序）

Rust 侧必须有等价实现——**打包态第 1 级不能用 `current_exe`**，因为那是 Tauri 自己：

1. `FREEHAND_BIN` 环境变量（无条件覆盖，`main.js:31`）；
2. `!is_packaged` 时 `<repo>/.venv/{Scripts,bin}/freehand[d]`（`main.js:32-36`）——Rust 后端下这条保留给
   「开发时用 Python 版 CLI」的过渡期，语义照抄；
3. **sidecar**（`main.js:37-38` 的 `resourcesPath/freehand/freehand` 对应物）；
4. `state.json.cli`（用户手选，`main.js:39-40`，仍要 `access(X_OK)` 复核「可能被移动」）；
5. `$PATH` 各目录 + `~/.local/bin` + `/opt/homebrew/bin` + `/usr/local/bin`（`main.js:41-51`）。
   注意 Windows 第 5 级要拼 `.exe`（`main.js:42-44` 现有实现只拼裸名 `freehand`，是已知缺陷，**Rust 侧要修**）。

「可执行」判定：Unix `access(X_OK)`；Windows 用 `is_file()` + 扩展名白名单（`.exe/.cmd/.bat`）。

#### 1.3.3 spawn 契约（`main.js:94`，逐字对齐）

```
Command::new(bin)
  .args(["web", "--background"])
  .current_dir(last_folder())          // main.js:87,94：无则 homedir；这是产品行为，决定「No project」的默认目录
  .stdin(Stdio::null())                // stdio: ["ignore","pipe","pipe"]
  .stdout(Stdio::piped())
  .stderr(Stdio::piped())
  .env_clear(false)                    // 不注入任何环境变量：FREEHAND_HOME/WEB_IDLE_S/WEB_BUILD 一个都不设
```

- **不注入环境变量是刻意的**（迁移文档 §1.2）。不要在 Rust 侧「顺手」设 `FREEHAND_HOME`。
- Windows 追加 `creation_flags(CREATE_NO_WINDOW)`（`CREATE_NO_WINDOW | CREATE_NEW_PROCESS_GROUP`），
  否则每次启动闪一个控制台黑框——这是 Electron 完全没有的问题。
- 超时 **45s**（`main.js:95-96`），超时 `kill()` 并 reject
  `"Local service startup timed out (45 seconds)."`（原文照抄，页面/用户看到的文案要对齐）。
- stderr **只保留最后 4000 字节**（`main.js:99`）。实现：单独 task 持续 drain（不 drain 会因 64KB 管道满而
  死锁），写进一个 `VecDeque<u8>`，超过 4000 从头部丢。

#### 1.3.4 首行 JSON 与校验（`main.js:100-110`）

- 读 **stdout 第一行**（`out.split("\n")[0]`），`JSON.parse`，取 `.url`；
- 校验三条，缺一即 `"The CLI returned an invalid local service address."`：
  `scheme == "http:"`、`host == "127.0.0.1"`、`query.token` 非空（`main.js:104-105`）；
- **只读 `url`**，忽略 `reused` / `stale` / `version`（`main.js:59` 的契约里它们存在，但壳不用）；
- 失败时的错误文案：`stderr.trim()` 非空则用它，否则 `` `freehand web --background exited with status ${code}` ``
  （`main.js:108`）。Rust 侧要把 stderr 当 String 透出，不要吞成 `exit status 1`。
- 顺序陷阱：**先拿首行，再等进程退出**（`main.js:100-110` 的 exit 回调里解析累积的 `out`）。进程是客户端模式，
  打印完就退，所以「先退出再读」也行；但**不能**只 `wait()` 不读 stdout。

#### 1.3.5 启动失败回环（`main.js:368-395`，必须逐字复刻）

`tauri-plugin-dialog` 的 `MessageDialogBuilder`：

| 顺序 | 按钮（`main.js:385`） | 行为 |
|---|---|---|
| 0 | `Retry` | 回到循环头（默认项 `defaultId: 0`） |
| 1 | `Choose CLI…` | `blocking_pick_file()` → `remember({cli})`（`main.js:387-390`） |
| 2 | `Open data folder` | `opener::open_path(FREEHAND_HOME \|\| ~/.freehand)`（`main.js:391`） |
| 3 | `Installation help` | 二级 info 框，正文含 `INSTALL` 那行 curl（`main.js:21`、`392-393`） |
| 4 | `Quit` | `app.exit(0)`（`cancelId: 4`，`main.js:386`） |

- 标题/正文照抄：`"Freehand recovery"` / `"The local service could not start"`，
  detail = `error + "\n\nConversations and credentials were not removed."`（`main.js:382-384`）。
- 找不到二进制时的 error 文案：`"The bundled CLI is missing. Reinstall Freehand, or choose an existing CLI for development."`（`main.js:381`）。
- ⚠spike：`OkCancelCustom` 只支持两个自定义按钮；五按钮要落成 `MessageDialogButtons` 的自定义形态
  （macOS 用 `NSAlert` 原生支持多按钮；Windows/Linux 若被限制为两项，退化为「五个动作的菜单式二次选择」，
  但**顺序与语义不能变**，验证时按 §5.4 检查）。
- 对话框**没有父窗口**（`main.js:382` 未传 `win`），Rust 侧同样不要 `set_parent`。

### 1.4 主窗口：加载 loopback URL（对齐 `main.js:196-273`）

`tauri.conf.json` 关键项（`app.windows` **留空**）：

```json
{
  "productName": "Freehand",
  "identifier": "com.microsoft.freehand",
  "build": { "frontendDist": "ui-shell" },
  "app": {
    "withGlobalTauri": true,
    "windows": [],
    "security": { "capabilities": ["main", "notice"] }
  },
  "bundle": { "externalBin": ["binaries/freehandd"], "createUpdaterArtifacts": true }
}
```

`src/main.rs` 里用 `WebviewWindowBuilder::new(app, "main", WebviewUrl::External(about_blank))` 起步，选项对齐
`main.js:199-208`：

| 项 | Electron（行号） | Tauri |
|---|---|---|
| 默认 1280×860 | `main.js:200` | `.inner_size(1280., 860.)` |
| min 420×480 | `main.js:200-203` | `.min_inner_size(420., 480.)` |
| 初始隐藏 | `main.js:203` | `.visible(false)` |
| 背景色按主题 | `main.js:204` | `.background_color(Color(0x0f,0x0f,0x11))`；`app.get_theme()` 判定 |
| macOS `hiddenInset` | `main.js:206` | `.title_bar_style(TitleBarStyle::Overlay).hidden_title(true)`（仅 macOS） |
| 图标 | `main.js:14-16` | `bundle.icon`；开发态 Dock 图标用 `app.set_activation_policy` + ⚠spike 的 Dock 图标 API |
| 无 preload / 无 node | `main.js:207-208` | 默认即无；**改用 `initialization_script`** 注入 shim（§2.1） |

窗口显示策略（`main.js:253-264` 的「三先到先 show」）在 Tauri 里只有两种信号，必须补一个超时：

```
.reveal = |w| if !shown { shown=true; w.show(); }
.on_page_load(|w, payload| if payload.event()==PageLoadEvent::Finished { reveal(w) })
+ spawn(async { sleep(8s); if !shown && window_alive() { reveal() } })    // 对应 did-fail-load 兜底
启动时 loadURL 换成 webview.navigate(address)
```

- **导航封锁**（`main.js:221-233`）：`.on_navigation(|url| { if Some(origin)==allowed { true } else { opener(url); false } })`。
  注意 Tauri 默认**不**打开新窗口，`window.open` 会静默失败——必须同时接管（§3.5）。
- **会话锚点**（`main.js:266-271`）：Tauri 的 `on_navigation` 不保证收到 `history.pushState` 的 hash 变化，
  改为 shim 监听（§3.6）。恢复时 `navigate(address + state.session)`（`main.js:376`）。
- `allowedOrigin` 是可变全局（`main.js:26`、`197`、`359`）：Rust 用
  `Arc<Mutex<Option<String>>>` 存 `scheme://host:port`，每次换端口更新，且**先更新再 navigate**。

### 1.5 插件清单（只要这些，多一个都算偏离）

| 能力 | 插件 | 备注 |
|---|---|---|
| 单实例 | `tauri-plugin-single-instance` | **最先注册**；回调 `get_webview_window("main").set_focus()` + 若最小化则 `unminimize()`（`main.js:311-314`） |
| 窗口状态 | `tauri-plugin-window-state` | `StateFlags::POSITION｜SIZE｜MAXIMIZED`。**不要**加 `FULLSCREEN`：Electron 全屏时不记 bounds（`main.js:214`） |
| 文件夹/另存/对话框 | `tauri-plugin-dialog` | `blocking_pick_folder()` / `blocking_save_file()`；必须在 `spawn_blocking` 里调 |
| 外部链接 | `tauri-plugin-opener` | `main.js:223,231,391` |
| 自动更新 | `tauri-plugin-updater` | §4 |
| sidecar / 无障碍 | `tauri-plugin-shell` | 仅 Rust 侧用 `sidecar()`，**不给页面 shell 权限** |
| 文件字节（拖拽 shim 用） | `tauri-plugin-fs` | 只授予 `$HOME/**` 读、只读、仅主窗口；或自写 `read_dropped_file` 命令（**推荐**，避免宽泛 scope） |
| 托盘 | **不加** | 现状没有托盘（迁移文档 §6.1）；加了会改变「关窗即退、服务续命」的退出语义 |
| 全局快捷键 | **不加** | 现状是应用内菜单 accelerator，全局注册会抢系统键 |
| 系统通知 | **不加** | 自绘通知卡（`notice.js:1-4` 说明了原因） |

菜单/窗口状态/单实例的**具体 API** 见 §1.7。

### 1.6 state.json 与旧数据迁移（`main.js:55-88`、`324`）

- 文件名保持 `state.json`，字段**完全不变**：`{ folder, bounds:{x,y,width,height}, session:"#id", cli, shortcuts }`。
- 位置：`app.path().app_config_dir()`（macOS `~/Library/Application Support/com.microsoft.freehand`）。
  Electron 是 `~/Library/Application Support/Freehand`（productName），**路径不同**。
- **一次性迁移**：新文件不存在时，依次尝试
  `~/Library/Application Support/Freehand/state.json`（mac）、`%APPDATA%\Freehand\state.json`（win）、
  `~/.config/Freehand/state.json`（linux），拷过去并写 `"migratedFrom":"electron"` 标记；失败静默（`main.js:71-73` 的口径）。
- `remember()` 语义：读-合并-写，**失败静默**（`main.js:67-74`）。写入用 tmp+rename（`recovery.js:9-15` 同款），
  但**不要**给 state.json 加 0600（Electron 没加，加了会让迁移后的文件权限与旧版不一致）。
- `isFolder` 用 `metadata().is_dir()`（`main.js:76-82`）；`rememberFolder(null)` 合法（「No project」，
  `main.js:88` 与 `preload.js:16` 的 `folder === null` 分支）。
- `draft-recovery.json` 同目录（`main.js:324`），规则见 §3.7。

### 1.7 菜单、单实例、窗口状态的实现细节

- **菜单重建而非改键**：Tauri 没有「改某项 accelerator」，正好对应 `buildMenu()`（`main.js:150`）的全量重建。
  `set_shortcuts` 校验通过后 `remember({shortcuts})` + 重建 + `set_menu`（`main.js:466-467`）。
- **macOS 应用菜单**：`SubmenuBuilder` 第一项 `PredefinedMenuItem::about`，其后**插入 Settings…**
  （`accelerator("settings","Mod+,")`，`main.js:154,156`），再 hide/hideOthers/unhide/quit。
  这是 Electron `role:"appMenu"` 的顺序，不能调。
- **windowMenu**：`SubmenuBuilder::new("Window").minimize().maximize().separator().close_window()`，
  macOS 上再调 `menu.set_as_windows_menu_for_nsapp()`。⚠spike：该 API 在 v2 的可用性。
- **View 里没有 role 的四项**：reload → `webview.eval("location.reload()")`；
  toggleDevTools → `webview.open_devtools()`（release 需开 `devtools` feature，否则菜单项要 `enabled(false)`）；
  zoom 三件套 → `set_zoom`；togglefullscreen → `set_fullscreen(!is_fullscreen)`。
- **Windows/Linux 的菜单归属**：`app.set_menu` 在 Windows/Linux 上是「给没有菜单的窗口设默认菜单」，
  已存在的窗口要用 `window.set_menu(...)`。安全做法：重建后对 `main` 窗口再 `set_menu` 一次。
  验证项见 §5.4。
- **快捷键字符串**：Electron 的 `Mod` → `CmdOrCtrl`（`main.js:153`）。校验规则照抄：
  白名单 10 个键（`main.js:459-460`，含未被菜单使用的 `panel`）、值必须匹配
  `/^(?:Mod\+)?(?:Alt\+)?(?:Shift\+)?[A-Z0-9,./;`=-]$/`（`main.js:463`）、必须含 `+`、
  **全局唯一**（`main.js:462`）、黑名单 11 个 `Mod+Q/W/R/L/T/C/V/X/Z/A`（`main.js:464-465`）。
  额外加一道 `Shortcut::from_str` 解析（Tauri 的解析器比 Electron 严，解析失败按 `Invalid or conflicting shortcut` 拒）。

---

## 2. IPC 面：9 invoke + 4 send + pathFor/onCommand

### 2.1 暴露方式：initialization_script（推荐）与两条退路

`preload.js:6-30` 暴露 `window.freehandDesktop`，`notice-preload.js:5-11` 暴露 `window.freehandNotice`。
Tauri 里**没有 preload**，等价物是 `WebviewWindowBuilder::initialization_script(include_str!("bridge/desktop.js"))`
——它在页面脚本之前、**每个 frame** 注入，和 preload 的执行时机最接近。

- 脚本内部用 `window.__TAURI_INTERNALS__.invoke(cmd, args)`；`withGlobalTauri: true` 时也可用
  `window.__TAURI__.core.invoke`。事件用 `__TAURI__.event.listen`。
- **前置条件**：capability 必须给远程源授权，否则 `__TAURI_INTERNALS__` 在远程页面里根本不存在（迁移文档 §6.2）。
  `capabilities/main.json`：

```json
{
  "identifier": "main",
  "windows": ["main"],
  "remote": { "urls": ["http://127.0.0.1:*"] },
  "permissions": [
    "core:default",
    "core:window:allow-start-dragging",
    "core:event:default",
    "dialog:allow-open", "dialog:allow-save",
    "opener:allow-open-url", "updater:default", "window-state:default"
  ]
}
```

  **⚠spike（第一天必做）**：端口每次都变（daemon `bind(0)`），`remote.urls` 的端口通配是否被 Tauri 的
  URLPattern 接受，决定整条路线。实测方法见 §5.3.1。
- **退路 B（端口通配不可用）**：app 起一个 `127.0.0.1:0` 的**控制 HTTP 服务**，把端口+一次性 token 写进注入脚本；
  `freehandDesktop` 用 `fetch` 打它，服务端按 `Origin` 头只放行 `http://127.0.0.1:<daemonport>` 并校验 token。
  这条等价于 `assertTrusted`（§2.2），代价是多一个监听端口与 CORS 面。
- **退路 C（不推荐）**：迁移文档 §6.4 的「后端注入 bridge + 后端调 Tauri API」。问题是 daemon 是**独立进程**，
  它拿不到 Tauri 的 IPC；要落地还得再造一条 app↔daemon 控制通道。除非同时放弃 sidecar 方案，否则不要选。

### 2.2 origin 校验的等价实现（`main.js:325-331`）

原实现两个条件：`event.sender === win.webContents` **且** `new URL(senderFrame.url).origin === allowedOrigin`。

Tauri 侧每个命令都收 `webview: tauri::Webview`，写一个 `guard(&state, &webview, expected_label) -> Result<(), String>`：

1. `webview.label() == expected_label`（`main` 或 `notice`）——对应 `sender === win.webContents`；
2. `webview.url()?.origin().ascii_serialization() == *state.allowed_origin.lock().unwrap()`
   ——对应 `origin === allowedOrigin`；
3. **不要**只依赖 capability：页面本身是远程 http，同源脚本本来就能调；capability 只决定「IPC 在不在」，
   不决定「谁在调」。这一段必须手写，否则任何被导航到的页面都能调 `pick-folder`（迁移文档 §6.2 的判断成立）。
4. 失败一律 `Err("Untrusted window".into())`（`main.js:330`）、缩略图分支 `"Untrusted window"`（`main.js:397`）。

通知窗只校验条件 1（label == `"notice"`），因为 `notice.js:59,66,70` 的判据就是
`sender !== win.webContents`；它的 origin 是 `tauri://localhost`，不参与 `allowedOrigin`。

### 2.3 9 个 invoke → 9 个 command

| # | preload 方法（`preload.js:8-15,23-27`） | channel | Tauri command | 参数 | 返回 | 额外校验/注意 |
|---|---|---|---|---|---|---|
| 1 | `pickFolder()` | `pick-folder` | `pick_folder` | — | `Option<String>` | `blocking_pick_folder().into_path()`；`createDirectory` 语义靠 OS 对话框；选中后 `rememberFolder`（`main.js:143-148`） |
| 2 | `lastFolder()` | `last-folder` | `last_folder` | — | `Option<String>` | 返回 `selectedFolder()`，不是 `homedir`（`main.js:276` vs `83-87`） |
| 3 | `setShortcuts(keys)` | `set-shortcuts` | `set_shortcuts` | `keys: HashMap<String,String>` | `()` | §1.7 全套校验；通过后重建菜单 |
| 4 | `saveAs(name)` | `save-as` | `save_as` | `name: String` | `Option<String>` | `defaultPath = basename(name ?? "artifact")`（`main.js:411`） |
| 5 | `restartService()` | `restart-service` | `restart_service` | — | `{ok:true}` | `restart_service(true)`，**stop=true**（`main.js:416`） |
| 6 | `checkUpdates()` | `check-updates` | `check_updates` | — | `{message:String}` | §4；DEV 直接返回固定文案（`main.js:429`） |
| 7 | `saveUIState(changes)` | `save-ui-state` | `save_ui_state` | `changes: serde_json::Value` | `()` | §3.7 的 key/长度/合并规则 |
| 8 | `ackUIState(changes)` | `ack-ui-state` | `ack_ui_state` | `changes: Value` | `()` | 按值比对逐条删（`recovery.js:24-35`） |
| 9 | `thumbnailFor(file)` | `file-thumbnail` | `file_thumbnail` | `path: String` | `String`（`data:image/png;base64,…` 或 `""`） | `main.js:399-404` 的**全部**前置拒绝条件逐条照抄 |

`file_thumbnail` 的前置拒绝（`main.js:399-404`）一个都不能少：非 darwin/win32 → `""`；含 `\0`；
非绝对路径；网络路径 `\\` 或 `//`；扩展名不在
`pdf|xlsx?|ods|docx?|odt|pptx?|odp|pages|numbers|key`；非普通文件；>64MB。然后 320×180、`isEmpty` → `""`。

### 2.4 7 个 send → 7 个 command（fire-and-forget）

`ipcRenderer.send` 的语义是「不等回复」。Rust 侧同样注册成 command，但页面 shim **不 await**，
并且失败只 `console.warn`——不能抛出到页面（Electron 的 `send` 也不抛）。

| # | preload（`preload.js:16-20`；`notice-preload.js:8-10`） | channel | Tauri command | 参数 | 行为 |
|---|---|---|---|---|---|
| 1 | `rememberFolder(folder)` | `folder` | `remember_folder` | `Option<String>` | `null` 合法；非目录忽略（`main.js:277`→`88`） |
| 2 | `attention()` | `attention` | `attention` | — | `unseenTurns += 1`；有 Dock → 徽标；否则 `request_user_attention`（`main.js:302-306`） |
| 3 | `focus()` | `focus` | `focus_window` | — | 最小化则 restore → show → focus（`main.js:278-283`） |
| 4 | `notify(t,b,id,look)` | `notify` | `notify` | `title,body,id,look{ok,dark,lang}` | 页态已判（`app.js:1784`），主进程再判 `!is_focused()`（`main.js:293`），然后**截断** title 200 / body 500 / lang 16（`main.js:295-296`） |
| 5 | `resize(h)` | `notice-resize` | `notice_resize` | `height: f64` | `0` → `hide()`；非 0 且当前不可见 → 定位 + 无激活显示（`notice.js:58-64`） |
| 6 | `open(id)` | `notice-open` | `notice_open` | `id: String` | 置前主窗 + `tell("session", id)`（`main.js:285-291`） |
| 7 | `pointer(over)` | `notice-pointer` | `notice_pointer` | `over: bool` | `set_ignore_cursor_events(!over)`（`notice.js:65-68`） |

`notify` 的 `look` 归一化在 preload 完成（`preload.js:19-20`：`Boolean(ok)`、`Boolean(dark)`、`String(lang||"")`），
shim 必须原样归一化，否则 `String(undefined)` 会让页面文案走 `en` 分支（`notice.html:142`、`77-80`）。

### 2.5 3 个接收 channel → 3 个 event

| # | channel | 方向 | Tauri | payload 形状 | 备注 |
|---|---|---|---|---|---|
| 1 | `command` | main → 页面 | `app.emit_to("main", "command", {name, value})` | 对象（Tauri 只能单 payload） | shim 里 `cb(payload.name, payload.value)` 还原双参签名（`preload.js:29`）；**必须 emit_to**，不能广播到通知窗 |
| 2 | `notice` | main → 通知窗 | `app.emit_to("notice", "notice", note)` | `{title,body,id,ok,dark,lang}` | `notice.js:54` |
| 3 | `clear` | main → 通知窗 | `app.emit_to("notice", "clear", null)` | 无 | 主窗 `focus` 时清卡（`main.js:215-220`、`notice.js:73-75`） |

`command` 的 9 种 name 由 `app.js:5745-5763` 分发，**一个都不能改**：`new / settings / find / findtext /
findnext / findprev / folder(value) / sidebar / workbench(value) / session(value)`。注意 `dialog.open` 时
整个分发短路，只有 `settings` 例外（`app.js:5747-5751`）——这条是页面自己的逻辑，壳不用管，但回归测试要覆盖。

### 2.6 页面侧调用点（迁移回归的清单依据）

| API | 页面位置 |
|---|---|
| `desktop.platform` | `app.js:5304`（注意是 `=== "darwin"` 判等） |
| `attention()` | `app.js:1785` |
| `notify(...)` | `app.js:1793-1795` |
| `focus()` | `app.js:1803` |
| `pathFor()` | `app.js:3616` |
| `thumbnailFor()` | `app.js:3645-3655` |
| `pickFolder/rememberFolder/lastFolder` | `app.js:5581-5593`、`5786` |
| `onCommand()` | `app.js:5745` |
| `restartService()` | `workbench.js:2068-2073`、`app.js:5006-5017` |
| `checkUpdates()` | `workbench.js:2076-2077` |
| `saveAs()` | `workbench.js:139` |
| `setShortcuts()` | `workbench.js:18` |
| `saveUIState/ackUIState` | `state.js:25`、`state.js:59` |

**`desktop.platform` 必须返回 `process.platform` 的原值**：`darwin` / `win32` / `linux`。
Rust 的 `std::env::consts::OS` 给的是 `macos` / `windows` / `linux`，**不转换就直接丢掉了 `.desktop.mac` 类**
（`app.js:5304`），整个 macOS 无边框布局与拖拽区（`app.css:126-138`）全部失效。

---

## 3. 功能对齐清单

| 功能 | Electron 依据 | Tauri 实现路径 | 验收 |
|---|---|---|---|
| 自绘通知第二窗口 | `notice.js:27-47` | `WebviewWindowBuilder(label="notice", WebviewUrl::App("notice.html"))` + `.transparent(true).decorations(false).always_on_top(true).skip_taskbar(true).resizable(false).movable(false).shadow(false).focused(false).visible(false)`；macOS `.title_bar_style` 不设，改 `window.set_visible_on_all_workspaces(true)`；`.accept_first_mouse(true)` ⚠spike | §5.4 |
| 通知定位 | `notice.js:17-23` | `cursor_position()` → `monitor_from_point()` → `work_area` 右上角 −6px，384×320。**只在隐藏时定位** | §5.4 |
| 点击穿透 | `notice.js:43,63,67` | `set_ignore_cursor_events(true)` 初始真；`pointer(true)` 时置假 | §5.4 |
| 无激活显示 | `notice.js:63` `showInactive()` | ⚠spike：Tauri 无 `showInactive`。依次尝试 `show()`（观察是否抢焦点）→ 抢焦点则 macOS 用 objc2 `orderFrontRegardless`，Windows 用 `ShowWindow(SW_SHOWNOACTIVATE)` | §5.4 |
| 通知音 | `notice-sound.js` 全文 + `notice.html:130-139` | **Rust 侧 `rodio` 合成**（照搬 `VOICES`/`CHIMES` 数据表、`strike()` 的包络与 `chime()` 的 lowpass 5200Hz、`ok=false` 降八度且 ×0.8、400ms 节流）。WKWebView 的 autoplay 策略 Tauri 不暴露（迁移文档 §7 坑 3） | §5.4 |
| 卡片行为 | `notice.html:74,90-120,141-174` | `notice.html` **原样**放进 `frontendDist`，只把 `window.freehandNotice` 由 shim 提供。`MOST=3`、`LIFE=7000`、悬停暂停、`resize(0)` 等全部由页面自理，壳不要插手 | §5.4 |
| 缩略图 | `main.js:396-408` | macOS `QLThumbnailGenerator` 或 `NSWorkspace.icon(forFile:)`（320×180 PNG data URL）；Windows `IShellItemImageFactory`；Linux 恒 `""`（`app.js:3648` 已能接受） | §5.3 |
| Dock 徽标 / 任务栏提醒 | `main.js:302-306`、`215-220` | `app.set_badge_count(Some(n))`（macOS/Linux）；Windows 无徽标 → `window.request_user_attention(Informational)`；获焦清零并 `set_badge_count(None)` | §5.4 |
| 拖拽 shim（不改 app.js） | `app.js:3630-3661,5363-5385`、`preload.js:22-28` | §3.2 | §5.3 |
| 拖窗（macOS） | `app.css:126-138` | §3.3 | §5.4 |
| `__terminal__` 子命令 | `bundle_entry.py:4-6`、`terminals.py:34-35` | `freehandd` 的 argv 分派：`argv[1]=="__terminal__"` → 起 pty 并把 shell exec 上去。**桌面壳只需保证它与 sidecar 是同一个二进制** | §5.3 |
| 崩溃恢复 + ping 重启 | `main.js:116-137,341-367` | §3.4 | §5.2 |
| 更新前 busy 检查 | `updates.js:107-110` | §4.3 | §5.5 |

### 3.1 通知窗的静态资源

`notice.html` 依赖 `build/icon.png`（`notice.html:151`）和 `notice-sound.js`（`notice.html:71`）。
把 `desktop/build/icon.png`、`desktop/notice.html`、`desktop/notice-sound.js` 放进 `ui-shell/` 根，
目录结构保持 `ui-shell/build/icon.png`，HTML 一行不改。
`frontendDist` 还必须有一个 `ui-shell/index.html`（Tauri 构建要求存在）；它**永不被加载**。

`notice.html:5-6` 的 CSP 是 `script-src 'self' 'unsafe-inline'`。Tauri 的初始化脚本是原生注入、不受 CSP 约束，
所以 `freehandNotice` 照旧可用；但**不要**给 `ui-shell` 加 Tauri 的 CSP 修改，保持原文。

### 3.2 拖拽 shim：把 `Vec<PathBuf>` 变成页面期望的 `File`/`DataTransfer`（不改 app.js）

页面现状（三处触发点）：

- `#file` 隐藏 input（`index.html:131`），由 `#attach` 点击触发（`app.js:5361-5362`）→ `attach([...files])`，`asPaths=false`；
- `document` 上的 dragenter/dragover/drop（`app.js:5366-5385`）→ `attach([...event.dataTransfer.files], event.shiftKey)`；
- 输入框 `paste`（`app.js:5356-5359`）→ `attach([...clipboardData.files])`。

`attach()` 依赖 `pathOf(file)`＝`desktop.pathFor(file)`（`app.js:3616`），并对文本/图片调 `file.text()` /
`FileReader.readAsDataURL`（`app.js:3671-3676`）。所以 shim 必须同时提供 **路径** 与 **内容**：

1. **路径注册表**：模块级 `const paths = new WeakMap()`；`pathFor(file)` = `paths.get(file) || ""`。
   这精确复刻 `webUtils.getPathForFile` 对「同一次拖拽产生的 File」返回路径、对「粘贴数据」返回 `""` 的语义。
2. **拖拽事件源**：`listen("tauri://drag-drop", …)`（Rust 侧 `DragDropEvent::Drop { paths, position }`）。
3. **造 File**：对每个 path 调自写命令 `read_dropped_file(path, max_bytes)` 拿字节，`new File([bytes], basename, {type})`，
   `paths.set(file, path)`。**类型判定用扩展名映射**（与 `app.js:3605-3615` 的 `isText` 口径一致：文本/图片才读全量；
   其它类型只 `stat` 拿 `size`，用空 Blob 造 File 并 `Object.defineProperty(file, "size", {value: realSize})` 覆盖）。
   理由：64MB 的 PDF 不该在拖拽瞬间全读进内存，而 `attach()` 对带路径的二进制文件**不读内容**，只记录
   `{name, size, path}`（`app.js:3641-3655`）。
4. **派发**：`new DataTransfer()` → `dt.items.add(file)` → `new DragEvent("drop", {dataTransfer: dt, clientX, clientY, shiftKey:false, bubbles:true, cancelable:true})` → `document.dispatchEvent(ev)`。
   `app.js:5364` 只检查 `dataTransfer.types.includes("Files")`，`DataTransfer` 构造器在 WebView2 与 WebKitGTK 上可用，
   WKWebView 14.1+ 可用（⚠spike：在 macOS 上确认 `items.add` 后 `types` 含 `"Files"`）。
   同时**先补发一对 dragenter/dragover**，让 `#composer` 的 `.drop` 类先亮再落（视觉与现状一致，`app.js:5366-5372`）。
5. **Shift 变体**：`app.js:5383` 把 `event.shiftKey` 传给 `asPaths`。shim 需要知道 Shift 状态：
   Rust 的 drop 事件不带修饰键，因此在 `tauri://drag-over`/`drag-enter` 阶段用页面自己的 `dragover` 监听
   记录 `shiftKey`（页面仍会收到 `dragover`？——**不会**，`dragDropEnabled:true` 时 HTML5 拖拽事件被吞）。
   替代：shim 在 **`keydown`/`keyup` 里维护 `window.__shift`**，drop 时用它构造 `shiftKey`。
   若要完全等价，需 Rust 侧读修饰键（Tauri 未暴露）→ 接受这一处近似，并在 §5.3 的用例里固定行为。
6. **`<input type=file>` 与附件按钮**：`<input>` 的 File **没有任何路径**（Tauri 无 `getPathForFile` 等价物），
   二进制附件会落到 `app.js:3658-3661` 的 "Requires a local file path" 分支——这是**回归**，必须补：
   shim 在 document 上用**捕获阶段**监听 `#attach` 的 click，`stopPropagation()` 阻止 `app.js:5361` 的处理器，
   改开 `blocking_pick_files()`，把返回路径走与拖拽**完全相同**的「造 File + 注册路径 + 派发 drop」流程。
   这样 `#file` 永远不产生无路径的 File。
7. **粘贴**：剪贴板里的文件本身没有路径，Electron 里靠 `getPathForFile` 也未必有；此路径维持现状
   （文本/图片可读，二进制报同一条提示），不算回归，验收里单独标注。

### 3.3 拖窗 shim（只在 macOS 需要）

**关键事实**：`-webkit-app-region` 的三条规则**全部嵌套在 `.desktop.mac` 下**（`app.css:126-130`），
而 `.desktop.mac` 只在 `desktop.platform === "darwin"` 时添加（`app.js:5304`）。因此：

- Windows / Linux 上根本不走这套 CSS，保留系统标题栏（`decorations: true`）即可正常拖窗；
- **只有 macOS** 是 `Overlay` 无边框，而 WKWebView **不实现** `-webkit-app-region` → 窗口拖不动、红绿灯区域
  与页面顶部重叠。

shim 方案（不改 CSS）：在**捕获阶段**监听 `mousedown`，命中下列条件时 `getCurrentWindow().startDragging()`：

- `event.target.closest("#head, #drawer > header, .drag")` 命中（对应 `app.css:126-128`）；
- **且**未命中 `closest("button, a, input, textarea, select, [contenteditable], [role=button], .pop, dialog[open]")`
  （对应 `app.css:129-130` 的 `no-drag`，以及 `app.css:134-136` 的「弹层打开时整条边都不是拖拽区」）；
- 且 `event.button === 0`，且当前没有 `dialog[open]` / `body > .pop`（用 `document.querySelector` 判）。

**不要**给 `#head` 加 `data-tauri-drag-region`：Tauri 的该属性对子元素不自动 `no-drag`，
而 `#head` 里有按钮与**可编辑标题**（`app.css:258` `h1[contenteditable]`），会导致点标题/点按钮就拖窗。

### 3.4 心跳与崩溃恢复（`main.js:116-137`、`341-367`）

**心跳**：`tokio::spawn` 每 60s 一次，`GET {origin}/api/ping` + `Authorization: Bearer <token>`，超时 5s；
`misses` 在 `ok` 时归零否则 +1；`>= 2` 时归零并 `restart_service(false, bin)`，**异常吞掉**（1 分钟后再来）。
`!address || !win` 直接 return（`main.js:119`）。

**`restart_service(stop, bin)` 六步，顺序不能变**（`main.js:348-367`）：

1. **重入保护**：模块级 `Mutex<Option<Shared<Future>>>`；第二个调用者拿到同一个 future，不是新起一次
   （`main.js:349,363-366`）。实现用 `tokio::sync::Mutex` 存 `Arc<OnceCell<...>>` 或直接
   `if let Some(h)=restarting.take() { h.await; }`。
2. `hash = webview.url().fragment()`，无窗口则 `state.session`（`main.js:351`）。
3. 页面内执行 `keepDraft(); saveDrafts(); document.body.inert = true; notice('Reconnecting to the local service…');`
   （`main.js:352-353`）。原文逐字，含 `inert` 与省略号字符。
4. `stop && address` 时：`POST /api/shutdown {}`，然后**固定 sleep 750ms**（`main.js:354-357`）。
5. `start_server(bin)` → 更新 `allowedOrigin` → `replay_recovery()`（先 POST `/api/workbench/state {changes}`，
   **成功后才** `ack`，`main.js:341-347`）。
6. `webview.navigate(address + hash)`；finally 里 `document.body.inert = false`，**失败也要执行**
   （`main.js:365`）。

`callService`（`main.js:332-340`）统一带 `Authorization: Bearer` + `Content-Type: application/json`，超时 **10s**，
非 2xx 抛 `data.error || "The local service refused this operation."`。相对路径拼在 `origin` 后（**丢掉 query**）。

### 3.5 链接外开

`main.js:222-225` 对 `http(s)` 一律 `shell.openExternal` 且 `deny`。Tauri 侧两道：

1. `on_navigation` 返回 `false` 并对 `http(s)` 调 `opener::open_url`（覆盖地址栏/整页跳转）；
2. shim 覆写 `window.open` + document 捕获 click 处理 `a[target=_blank]`（Tauri 默认不建新窗口，否则「点了没反应」）。

### 3.6 会话锚点

`main.js:266-271` 在 `did-navigate-in-page` + `isMainFrame` 时把 `url.hash` 写 `state.json.session`。
Tauri 无此事件，shim 里：

- 监听 `hashchange`（`app.js:5774` 已有自己的处理器，互不干扰）；
- 包一层 `history.pushState` / `replaceState`（页面自己会 pushState，注释里明说「不触发 hashchange」）；
- 两处都调 `remember_session({hash})`，由 Rust 校验 `starts_with('#')` 且长度 ≤ 200 后写盘。

### 3.7 UI 偏好写前日志（`recovery.js` 全文）

| 规则 | 出处 | Rust 实现 |
|---|---|---|
| 允许 key：`freehand.*` 或 `folded/next/noside` | `recovery.js:4` | `key.starts_with("freehand.") || ["folded","next","noside"].contains(&key)` |
| key 长度 ≤200 | `recovery.js:19` | 同 |
| 值：对象→浅合并，标量→覆盖 | `recovery.js:20` | `serde_json::Value` 的 object 判定**必须排除数组**（`recovery.js:5`） |
| 上限 96MB | `recovery.js:11` | 序列化后字节数，超限报 `"Draft recovery storage exceeds 96 MB"` |
| tmp + rename + 0600 | `recovery.js:13-14` | Unix `OpenOptions::mode(0o600)`；Windows 忽略 mode |
| ack 按值比对逐条删 | `recovery.js:24-35` | 用结构相等（`Value == Value`），不要用字符串比较——`JSON.stringify` 的顺序敏感是 JS 实现细节，照抄会误删 |
| 读损坏 → `{}` | `recovery.js:7` | 同 |

---

## 4. 自动更新

### 4.1 机制换算

| Electron（`updates.js`） | Tauri |
|---|---|
| 发现：GitHub REST 自己打（`updates.js:6-28`） | **保留这段发现逻辑**（preview 要看到 prerelease 且版本号可以不带后缀，`updates.js:24-26`），发现后把 endpoint 钉到该 tag |
| 安装：electron-updater + generic feed 指 tag 目录（`updates.js:146-147`） | `tauri-plugin-updater`，`UpdaterBuilder::new().endpoints(vec![format!("{RELEASES}/download/{tag}/latest.json")])` ⚠spike：运行时改 endpoints 的 API 名 |
| 产物名硬编码（`updates.js:30-39`） | 平台 key 表：`darwin-aarch64` / `darwin-x86_64` / `linux-x86_64` / `windows-x86_64`（**不是** target triple） |
| `files[].sha512` 校验（`updates.js:158-160`） | `latest.json` 里的 `signature` = `.sig` 文件内容（minisign），由 updater 强制校验，**不可关闭** |
| `freehandMacSigned` 字段（`updates.js:150-151`） | 没有消费者：未签名 mac 构建**干脆不在 `latest.json` 写 `darwin-*` 条目**，自然只能手动下载 |
| `allowDowngrade=false`（`updates.js:81-82`） | updater 默认不降级（版本比较），加断言测试 |
| 两段式：下载与安装各自确认（`updates.js:164-168`、`99-130`） | Rust：`check()` → `update.download(on_chunk, on_finish)` → 二次确认 → `update.install(bytes)`。**不要**用 JS 的 `downloadAndInstall` 一把梭 |
| macOS 先让原生 updater 校验再停机（`updates.js:52-66`、`111-114`） | Tauri 的 `download()` 返回字节、签名在下载时即校验，**顺序天然满足**；把「校验完成」当成 `download()` 成功 |
| 失败降级 `manual()`（`updates.js:88-97`） | 原样：无匹配安装包 → 「Open release page」；有 → 「Open installer download」 |

### 4.2 配置与签名

```json
{
  "bundle": { "createUpdaterArtifacts": true },
  "plugins": {
    "updater": {
      "pubkey": "<tauri signer 公钥原文>",
      "endpoints": ["https://github.com/microsoft/FreeHand/releases/latest/download/latest.json"],
      "windows": { "installMode": "passive" }
    }
  }
}
```

- 密钥：`tauri signer generate -w ~/.tauri/freehand.key`（+ 密码）。公钥进 `tauri.conf.json`；
  私钥与密码进 CI secret `TAURI_SIGNING_PRIVATE_KEY` / `TAURI_SIGNING_PRIVATE_KEY_PASSWORD`。
- **一次性风险**：公钥烧在已发布的应用里。密钥丢失 = 所有已安装用户再也收不到更新，只能手动装新版。
  所以在首次带更新能力的发布前，密钥必须离线备份两份，并在 README 写明恢复流程。
- 与 Apple/Authenticode 签名**无关**：那是分发签名（Gatekeeper/SmartScreen），minisign 只保护更新通道。

### 4.3 安装流程（逐行对齐 `updates.js:99-130`）

1. 读 `/api/ping`，`busy !== false` → 返回 `"Finish running tasks and close integrated terminals before installing."`（`updates.js:107-110`）；
2. `saveDrafts()`：页面执行 `keepDraft(); saveDrafts(); window.freehandStorage?.flush()`（`main.js:444-447`）；
3. `POST /api/shutdown {}`，成功后置 `stopped = true`；
4. `update.install(bytes)` → 应用重启；
5. 任一步失败且 `stopped` → `restart_service(false)`（`updates.js:123-125`）；失败且 `ready` 还在 →
   `"Installation could not start. Your update is kept; check Service Health and try again."`；否则走 `manual()`。

**触发时机**：`!DEV && !SMOKE` 时启动后 15s 一次（`main.js:378`），菜单项随时可点；**没有周期轮询**（README:152-154）。

### 4.4 开发环境跳过

- `DEV = !cfg!(feature = "custom-protocol") || tauri::is_dev()`；`check_updates` 直接返回
  `"Updates are available in installed releases, not development builds."`（`main.js:429` 原文）。
- `SMOKE` 时不排 15s 定时器（`main.js:378`），也不允许手动触发安装。
- 额外给一个 `FREEHAND_DESKTOP_CHANNEL=off` 环境变量，供「打包但不想检查」的调试场景（新增，默认不影响）。

### 4.5 产物与 CI

- 产物：mac `Freehand.app.tar.gz`（+.sig）+ `.dmg`；win `Freehand_<v>_x64-setup.exe`（+.sig）；linux
  `Freehand_<v>_amd64.AppImage.tar.gz`（+.sig）+ `.deb` + `.rpm`（rpm 无自更新，走 manual，`updates.js:136-141` 同口径）。
- `latest.json`：由 publish job 合并生成，结构按迁移文档 §6.5 的平台表；**每个 job 不要**开
  `includeUpdaterJson`（会互相覆盖）。
- CI 矩阵：`macos-15`(arm64)、`macos-15-intel`、`ubuntu-24.04`、`windows-latest`（新增，对应「Windows 原生」决策）。
- 发布 job 保留 `release-updates.js` 的三条防呆（`release-updates.js:89-132`），改写成 Rust xtask：
  ① `commit` 必须是 40 位 sha；② 已存在同名 tag 的 release → 拒绝，**什么都不覆盖**；
  ③ tag 若存在必须指向同一 commit（含 annotated tag 最多 5 层解引用，`release-updates.js:101-108`）。
  另外保留：输出目录必须先不存在（`release-updates.js:34`）、目录内容必须**恰好**是期望集合（`release-updates.js:110-114`）、
  生成 `SHA256SUMS-desktop.txt`（`release-updates.js:82-86`）。
- 原 `merge()` 的 `blockmap` 逻辑（`release-updates.js:57-61`）整体删除；`sha512` 校验改为「`.sig` 存在且能被
  `minisign-verify` 用公钥验过」，并把 `.sig` 内容写进 `latest.json.signature`。

---

## 5. 验证方案

### 5.1 冒烟测试（对齐 `main.js:234-252`）

保留同一个 report 对象，字段逐字不变：

```
{ title, page, bridge, about, headerButtons, workspaceOverview, ready, signedIn }
```

- 判定：`page && ready && bridge === "function"` → exit 0，否则 1。
- `bridge` 断言值仍是 `"function"`（`main.js:241` 取 `typeof window.freehandDesktop?.pickFolder`）——
  这一条同时验证了「远程页里 IPC 存在」，是 §2.1 那个 ⚠spike 的最快信号。
- `signedIn: !location.search.includes('token=')`（`main.js:245`）验证了页面已从 `?token=` 地址进入；
  **这一条比 `page` 更能发现「token 没被 auth.js 存进本 origin」的问题**。
- 就绪等待：轮询 `view.overview` 最多 10s（`main.js:236-238`）。
- **Tauri 拿不回 `eval` 的返回值**，需要一条回传通道：用 `tauri::ipc::Channel`（smoke 专用 command
  `smoke_report(report)`）或 dev-only 的 `POST /api/desktop/smoke`。前者不增后端面，推荐。
- `--shot`：`WebviewWindow::screenshot()` ⚠spike（v2 是否暴露）；无则用平台截屏命令，路径语义照 `main.js:246-248`。
- **隔离 userData**：`main.js:310` 先把 `userData` 指到临时目录，否则冒烟会撞上正在运行的 app 的单实例锁，
  「静默通过」。Tauri 无 `app.setPath`，在 `Builder::build()` **之前**改 `HOME`（macOS）/`APPDATA`（Windows）/
  `XDG_CONFIG_HOME`（Linux）到 `mkdtemp`，并置 `state_dir_override`。**不要**动 `FREEHAND_HOME`——Electron 的
  冒烟也照样连真实服务（`main.js:310` 只改桌面状态目录），改了反而测不到真实就绪路径。

### 5.2 打包产物冒烟（三平台必做，可自动）

| 用例 | 步骤 | 期望 |
|---|---|---|
| 冷启动 | 安装后首启 | 无空白窗口阶段；页面画出第一帧才 show（`main.js:253-264` 语义） |
| 就绪 | 记录 sidecar stdout 首行 | 合法 `http://127.0.0.1:<p>/?token=…`；无 stderr 噪声 |
| 关窗不清 turn | 发一个长任务，关窗；`curl -H "Authorization: Bearer $T" http://127.0.0.1:$P/api/sessions/$ID` | `busy` 仍为真；重开 app 回到同一会话且回复完成 |
| 服务比 app 久 | 退出 app 后 ping | 仍 200；`~/.freehand/web.json` 仍在 |
| 复用 | 立刻再启 | 端口不变，首行 `reused:true` |
| 单实例 | 再启一次（`open -n` 会绕过，要用正常启动） | 不出现第二个窗口；已有窗口 `set_focus` + 从最小化恢复（`main.js:311-314`） |
| 服务被杀 | 关掉 daemon（`kill` + 删 `web.json`），等 ≤2 分钟 | 页面出现 `Reconnecting…`，随后自动恢复并停在原会话（`main.js:128-135`） |
| 崩溃回环 | `FREEHAND_BIN=/nonexistent` 启动 | 出五按钮对话框；`Retry` 能成功、`Quit` 退出（`main.js:382-393`） |
| 会话恢复 | 在会话里按 `#id`，退出重开 | 直接停在 `#id`（`main.js:266-271,376`） |
| 窗口位置 | 移动/缩放后退出重开 | 位置尺寸还原；**最大化时退出也应还原最大化** |

### 5.3 IPC 与拖拽的端到端测试

#### 5.3.1 远程 IPC 通道（第一个 spike，决定路线）

```
1. 正常启动，确认 report.bridge === "function"（远程 origin 下 IPC 已注入）
2. 换端口重启 daemon（kill + 再启，端口必然变），再跑一次
   → 若第二次 bridge 变成 "undefined"，说明 remote.urls 的端口通配不生效，走 §2.1 退路 B
3. 在页面里 eval：location.href = "http://example.com"
   → 窗口必须不跳走（on_navigation 拦住），且系统浏览器被打开（opener）
4. 在页面里 eval：window.open("https://example.com")
   → 同样外开，不新建窗口、不导航
```

#### 5.3.2 九个 invoke（逐条脚本驱动，可在真页面上 eval）

脚本里对每个 API 调一次并回传结果；断言按 `main.js` 的行号口径：

| 用例 | 调用 | 期望 |
|---|---|---|
| `lastFolder` 与 `pickFolder` 语义不同 | 先用 `rememberFolder(null)`，再 `lastFolder()` | 返回 `null`（不是 home），对应 `main.js:276`+`83-86` |
| 记住文件夹 | `rememberFolder("/tmp/x")` → 重启 app | `state.json.folder` 保持；`startServer` 的 cwd 是它（`main.js:94`） |
| 非法文件夹 | `rememberFolder("/etc/passwd")` | 被忽略，`state.json` 不变（`main.js:88`） |
| 快捷键校验 | `setShortcuts({"new":"Mod+W"})` | 抛 `Invalid or conflicting shortcut`（黑名单，`main.js:464`） |
| 快捷键冲突 | `setShortcuts({"new":"Mod+K","switcher":"Mod+K"})` | 抛错（唯一性，`main.js:462`） |
| 快捷键生效 | 合法改键后按新键 | 菜单加速键与新键一致，旧键失效（重建，`main.js:467`） |
| 另存为 | `saveAs("a/b/../c.txt")` | 默认文件名是 `c.txt`（`basename`，`main.js:411`） |
| 缩略图 | 对 1 个 PDF 调 `thumbnailFor` | `data:image/png;base64,` 前缀；Linux 恒 `""`；对 `.exe`/超 64MB/相对路径/UNC 路径一律 `""` |
| UI 状态 | `saveUIState({"freehand.x":1})` → 看 `draft-recovery.json` | 有该 key，权限 0600；`ackUIState` 后 key 消失 |
| UI 状态拒绝 | `saveUIState({"evil":1})` | 抛 `Invalid UI preference key`（`recovery.js:19`） |
| 重启服务 | `restartService()` | 端口变化、`address` 更新、页面回到原 `#session`、`body.inert=false` |
| 并发重启 | 连调两次 `restartService()` | 只起一个 daemon（看 `web.json` 的 pid 与端口），对应 `main.js:349` |
| 更新（DEV） | `checkUpdates()` | 返回 `Updates are available in installed releases…`（`main.js:429`） |

#### 5.3.3 七个 send

| 用例 | 操作 | 期望 |
|---|---|---|
| `attention` | 失焦时触发 | macOS Dock 徽标数字递增；获焦归零；Windows 任务栏闪烁（`request_user_attention`） |
| `focus` | 最小化后 `focus()` | 恢复 + 置前 |
| `notify` | 失焦 + 设置 `notify=system`，让一轮结束 | 右上角卡片；标题截断 200、正文 500（`main.js:295-296`）；`ok` 决定勾/叹号（`notice.html:153`） |
| `notify` 静音 | 窗口**聚焦**时触发页面 notify | 不出卡（`main.js:293`） |
| `notice-pointer` | 鼠标进出卡片 | 卡片外点击穿透到下层窗口；卡片内可 hover/点 × |
| `notice-open` | 点卡片 | 主窗置前 + 打开该会话（`main.js:285-291`）——**重点验「置前」，见 §6.4** |
| `notice_resize(0)` | 三张卡自动消失后 | 通知窗 `hide()`，不是留个透明窗口挡点击 |

#### 5.3.4 通知音

自动化只能验「Rust 播放函数被调用 + 数据表一致」：单测把 `VOICES`/`CHIMES` 逐项与
`notice-sound.js:8-38` 比对（频率、delay、length、voice、level、`DEFAULT_CHIME="chord"` 第 39 行），
并验证 `ok=false` 时 shift=0.5、level×0.8（第 62-64 行）。**听感**只能手工（§5.4）。

#### 5.3.5 拖拽（可半自动）

shim 暴露一个仅供测试的 `window.__freehandDragSimulate({paths, shiftKey, position})`（release 保留亦可，
因为它只影响本窗口），直接注入 Rust 那层会发的 drop 事件：

1. 拖 1 个 `.png` 到窗口 → `#composer` 有 `.drop` 类（`app.js:5370`）→ 出现图片附件；断言 `pathFor(file)` 非空；
2. 拖 1 个 `.pdf` → 附件 chip 的 `path` 等于真实路径（`app.js:3643`），且触发 `thumbnailFor`；
3. 拖 1 个 `.py` → 走 `file.text()` 分支，内容进附件（`app.js:3671`）；
4. `shiftKey=true` 拖任意文件 → **不产生附件**，路径带引号插进输入框（`app.js:3637`、`3620-3624`、`5383`）；
5. 点附件按钮 → 走系统选择框 → 结果与拖拽**同形**（第 3.2 节第 6 点）；
6. 回归断言：`#file` 的 change 处理器从未产生「无路径 File」——即不出现 "Requires a local file path" toast（`app.js:3658-3660`）。

真实 OS 拖拽（Finder/Explorer/Nautilus 起拖）**只能手工**。

#### 5.3.6 `__terminal__`

- 直接跑：`freehandd __terminal__ /bin/sh`，输入 `echo hi; exit`，stdout 有 `hi`，退出码 0；
- 在 app 里开 Terminal 面板，`echo ok`、`stty size`（应为 30×100 量级，对应 `terminals.py:30`）、`Ctrl-C`、
  关面板后进程被回收；
- 断言终端子进程的 exe 是 **sidecar**，不是 Tauri 主程序（见 §6.5）。

### 5.4 更新流程离线测试（不碰线上 release）

```
1) 测试密钥：tauri signer generate -w ./test.key（密码 test）
2) 用 --config 覆盖 pubkey 为该密钥公钥、endpoints 指向本地：
   tauri build --config '{"plugins":{"updater":{
     "pubkey":"<test pub>","endpoints":["http://127.0.0.1:8000/latest.json"]}}}'
3) 造旧版本：把 tauri.conf.json 的 version 改 0.1.0 构建并安装
4) 造新版本：0.1.2 构建产物 + .sig；写 latest.json（platform 表见迁移文档 §6.5），
   把 version 改 0.1.0 重新构建旧包（顺序上先出新包再改回）
5) 起 feed：python -m http.server 8000（目录里放 latest.json 与产物）
6) 启动 0.1.0 → 检查更新 → 下载 → 重启安装 → 版本变 0.1.2
```

反向用例（每条都必须失败且**不安装**）：

| 篡改 | 期望 |
|---|---|
| 产物字节改一个 | 签名校验失败，弹 manual 兜底，不安装（`updates.js:172-174` 同口径） |
| `latest.json` 的 `signature` 改一位 | 同上 |
| `version` 等于当前版本 | 提示 `You're up to date on the preview channel.`（`updates.js:135`） |
| `version` 更低 | 不降级 |
| 只提供 `darwin-x86_64` 而当前是 arm64 | 拒绝（`updates.js:158-160` 的架构断言等价物） |
| daemon `busy=true` 时点安装 | `"Finish running tasks and close integrated terminals before installing."`（`updates.js:107-110`） |
| 下载后点 Later，再点检查 | 直接进安装确认，**不重新下载**（`updates.js:133`） |
| 换端口/换 daemon 后点安装 | 仍能 shutdown 与恢复 |

平台注意：

- **macOS**：自更新只在 `.app`（DMG 安装）上可测；`tauri dev` 与裸二进制不可测。签名身份必须与旧包一致。
  未签名构建应在 `latest.json` 里**没有** `darwin-*` 条目——用「有更新但只能手动下载」的用例验证。
- **Linux**：AppImage 需要 `APPIMAGE` 环境变量（由 AppRun 设），手工跑要 `--appimage-extract-and-run` 或在
  真 AppImage 里测；`.deb` 装出来的包可自更新；`.rpm` 必须走 manual。
- **Windows**：NSIS `installMode: "passive"`，换装会短暂出进度条；测「安装目录有中文/空格」与「无管理员权限」两种场景。

### 5.5 三平台矩阵：哪些只能手工验收

| 项 | 平台 | 为什么不能自动 |
|---|---|---|
| 红绿灯位置与 `#head` 避让（`app.css:790,802,813` 的 84px） | macOS | 视觉对齐 |
| 拖窗手感、双击标题区最大化 | macOS | 真实鼠标事件 |
| 通知窗透明/阴影/圆角、点击穿透、多显示器 DPI 切换 | 三平台 | 合成事件测不到窗口服务器行为 |
| 通知音听感（10 种 chime，默认 chord） | 三平台 | 主观 |
| 首启 Gatekeeper/SmartScreen 提示 | macOS/Windows | 系统 UI |
| WKWebView autoplay / AudioContext 冷启动 | macOS | 系统策略 |
| always-on-top 通知窗是否抢焦点/是否盖住全屏 app | Windows/Linux | 窗口管理器 |
| WebKitGTK `:has()`（`app.css:135-136`）与 `overflow: clip`（`notice.html:24`） | Linux | 依赖发行版 WebKitGTK 版本（≥2.40；Ubuntu 22.04 的 2.36 会坏） |
| AppImage 在无 FUSE 发行版 | Linux | 环境相关 |
| 真实 OS 拖拽（Finder/Explorer/Nautilus） | 三平台 | 跨进程 DnD |
| 签名/公证后的真实升级链（signed→signed） | macOS | 需要真证书 |

**必须写进验收单的两条**：① Linux 上先用 `ldd`/`WEBKIT_DISABLE_COMPOSITING_MODE` 之外的方式确认
WebKitGTK 版本；② macOS 的 84px 避让要在「侧栏折叠/展开」「drawer 打开」三种状态下各看一次
（`app.css:790,802,813` 三条规则分别覆盖）。

---

## 6. 最容易写错的 5 点

### 6.1 拖拽区：以为三平台都失效，或加了 `data-tauri-drag-region` 就完事

- 事实：`-webkit-app-region` 全部嵌在 `.desktop.mac`（`app.css:126-130`），而该类只在 `platform === "darwin"`
  时加（`app.js:5304`）。**Windows/Linux 保留系统标题栏就完全正常**；真正失效的只有 macOS（WKWebView 不实现该属性）。
- 后果（若按「三平台都改」的错误判断）：Windows/Linux 上把 `decorations` 关掉去做自绘标题栏 → 拖不动、
  无最小化/关闭按钮、失去系统窗口菜单。
- 后果（若只加 `data-tauri-drag-region` 到 `#head`）：标题输入框可编辑（`app.css:258`），点标题就开始拖窗，
  按钮点击被吞，弹层打开时也能拖（本应被 `app.css:134-136` 禁掉）。
- 正解：§3.3 的捕获式 `mousedown` + `startDragging()`，并把 `no-drag` 白名单与「弹层打开」判定一起抄过去。
- 自检：在 macOS 上分别点 `#head` 空白、标题、按钮、打开 dialog 后拖顶部——四种行为都要对。

### 6.2 拖拽路径：shim 只造了 `File`，没注册路径

- 页面判据是 `pathOf(file)`（`app.js:3616`）；`asPaths` 分支（`app.js:3637`）和二进制附件分支（`app.js:3641-3643`）
  都靠它。
- 后果：所有非文本/非图片附件落到 "Requires a local file path" toast（`app.js:3658-3660`），
  Shift+拖拽完全失效，缩略图永远拿不到（`app.js:3645-3655` 依赖 `desktop.thumbnailFor` → 又依赖路径）。
- 更隐蔽的坑：为了省内存用空 Blob 造 File 时，`file.size` 变成 0，附件 chip 显示 `0 B`（`app.js:3629,3643`），
  且 64MB 上限判定失效。必须用 `Object.defineProperty` 覆盖 `size`。
- 再一个：忘了补发 `dragenter/dragover`，`#composer` 的 `.drop` 高亮不出现（`app.js:5366-5372`），
  用户以为拖拽没被接受。
- 自检：§5.3.5 的 6 条全绿，且断言 `pathFor(file) === 真实路径`。

### 6.3 通知音：照搬 `AudioContext`，冷启动第一声永远没声

- `notice.js:34` 的 `autoplayPolicy: "no-user-gesture-required"` 是 Chromium 专属开关，Tauri 不暴露；
  WKWebView 的 `mediaTypesRequiringUserActionForPlayback` 默认包含 audio。
- 后果：`notice.html:135-138` 的 `catch` 把异常吞掉，**卡片正常出现、就是没声音**——最难被发现的一类 bug
  （用户只会说「通知不响」，日志里什么都没有）。
- 正解：音效移到 Rust（`rodio`），把 `CHIMES`/`VOICES` 当数据表照搬，并保留 400ms 节流
  （`notice.html:132`）与 `ok=false` 的降八度/×0.8（`notice-sound.js:62-64`）。
  chime 名要从页面传来（`note.sound !== false` 才响，`notice.html:170`），别写死默认值。
- 自检：冷启动（无人点过窗口）触发一次通知，能听到；连发两条间隔 <400ms，只响一声。

### 6.4 通知窗点了不置前：`focusable:false` + 没有 `showInactive` 等价物

- `notice.js:30` 的 `focusable:false` 是 `WS_EX_NOACTIVATE | HWND_TOPMOST`（Windows）/ 非 key 窗口（macOS），
  窗口自己不接受焦点；现有实现靠主进程在 `onOpen` 里显式 `restore/show/focus`（`main.js:285-291`）。
- 后果：点卡片「打开了会话但窗口还在后面」。macOS 上尤其明显（app 没被激活，Dock 也不亮）；
  Windows 上点击可能只激活通知窗。
- 两个连带坑：① Tauri 没有 `showInactive()`，`show()` 可能把 app 激活、把用户的输入焦点抢走
  （`notice.js:63` 的全部意义就是避免这个）；② `always_on_top` 在 Windows 上是 `HWND_TOPMOST`，
  会盖住全屏应用与 UAC 之外的任何界面，`set_ignore_cursor_events(true)` 没恢复就会留下一个挡点击的透明窗。
- 正解：`notice_open` → `unminimize()` → `show()` → `set_focus()`（顺序同 `main.js:287-289`）→ 再 `tell("session", id)`；
  隐藏用 `hide()` 而不是销毁（`notice.js:60`）；`pointer(false)` 必须真的把 `ignore_cursor_events` 置回 true。
- 自检：主窗最小化 + 通知卡出现 → 点卡片 → 主窗恢复且在最前、会话正确、通知窗消失。

### 6.5 sidecar：cwd / stdio / 首行 / 路径，任一处偏差都会让「服务比 app 活得久」失效

四个具体错法，每个都有独立后果：

1. **cwd 用 `current_dir()` 的默认值（app 所在目录）**：`main.js:94` 的 cwd 是 `lastFolder()`，
   它决定「No project」新会话的默认目录。写错 → 用户新会话全都落到 `/Applications` 或 `C:\Program Files`，
   而且是**静默**的。
2. **把 stderr 继承（`Stdio::inherit()`）**：daemon 若继承控制台，Windows 上关掉 app 后子进程仍挂着句柄，
   重装/卸载会失败；且拿不到 `main.js:99` 那「最后 4000 字节」的错误详情，失败对话框只剩 exit code。
3. **不 drain stdout 只 `wait()`**：管道 64KB 满后子进程写阻塞，45s 超时误报「启动超时」。
   反过来，**只读首行就从 pipe 上撤走**同样有风险（daemon 的 fd 若被继承，退出时 pipe 不会 EOF）。
   顺序必须是：持续 drain stderr → 读 stdout 到首行 → 等 exit（或超时 kill）。
4. **用 `resource_dir()` 找 sidecar**：`externalBin` 落在可执行文件同级（macOS `Contents/MacOS/`），
   `resource_dir()` 是 `Contents/Resources`。后果是「开发能跑、装完说 CLI missing」，然后掉进
   §1.3.5 的五按钮回环——用户第一次安装就看到错误框。
   另外 **Windows 忘了 `CREATE_NO_WINDOW`** 会每次闪黑框；**忘了 triple 后缀**则 `tauri build` 直接报
   "external binaries not found"。
5. 附带一条同源错误：`__terminal__` 若用 `current_exe()` 起子进程，frozen 语义下拿到的是 **Tauri 主程序**
   而不是 `freehandd`（`terminals.py:34` 的 `sys.executable` 在 Rust 侧对应 sidecar 路径）。
   后果：终端面板打开即崩或起一个 GUI。自检见 §5.3.6 最后一条。

---

## 7. 实施顺序（按「哪天能验证什么」排）

| 阶段 | 内容 | 当天可验证 |
|---|---|---|
| D1 | 空 Tauri 工程 + 单实例 + `binaries/` 占位 + **远程 origin 下 IPC 是否可注入**（§2.1/§5.3.1） | `report.bridge === "function"`；端口变化后仍成立。**这条不过，先走退路 B 再继续** |
| D2 | sidecar 启动链路 + 首行校验 + 五按钮回环 + `state.json` | 冷启动能出页面；`FREEHAND_BIN=/bad` 出对话框 |
| D3 | 心跳 + `restart_service` + recovery 重放 | 杀 daemon 后 ≤2 分钟自愈，停在原会话 |
| D4 | 菜单全套 + `command` 事件 + 快捷键重建 | 9 个菜单命令逐个触发；改键后立即生效 |
| D5 | 通知窗 + 音效（Rust）+ attention 徽标 | 卡片、点击置前、声音、徽标 |
| D6 | shim：拖拽 / 拖窗 / hash / 链接 / `#attach` | §5.3.5 六条 |
| D7 | 缩略图（mac+win）+ smoke | §5.1 report 通过 |
| D8 | updater + latest.json 合并 + minisign | §5.4 离线升级链 |
| D9 | CI 四平台矩阵 + 签名/公证 | 三平台产物冒烟（§5.2） |
