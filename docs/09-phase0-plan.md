# Phase 0 详细方案：前端 + Tauri 桌面端（在 Python 后端上）

> **历史文档（2026-12-23 更新）：桌面壳已改回 **Electron + TypeScript**，Tauri 相关文件/命令（`src-tauri`、`tauri-shim.js`、Tauri commands/events）已删除；现行桌面实现见 `desktop/src/*.ts` 与 `docs/25` §6。**

本方案只做**前端与桌面端**，后端继续用现有 Python `freehand web --background`。Rust 重构（Phase 1）不在本阶段范围内。

验收总纲见 [08-phase0-frontend-desktop.md](08-phase0-frontend-desktop.md)；本文是可执行方案。

---

## 0. 进度（2026-12-03 实测）

### 已达成

**最小可运行壳**已在 Windows 原生跑通，证据如下：

| 项 | 结果 |
|---|---|
| 后端原生运行 | 上游 `cli.py` 的 win32 守卫改为放行；`freehand web --background` 返回 `{"url":"http://127.0.0.1:58943/?token=…"}` |
| 进程组等价 | `start_new_session` → `CREATE_NEW_PROCESS_GROUP`；`os.killpg` → `taskkill /F /T`（`wincompat.py`） |
| `bash -lc` 语义 | `wincompat.find_bash()` 定位 Git for Windows 的 bash，不静默退化成 `sh` |
| Tauri 窗口 | 窗口标题 `FreeHand`，加载真实后端 URL |
| 远程 origin IPC | `capabilities.remote.urls: ["http://127.0.0.1:*"]` **可用**，随机端口页面能 `invoke` |
| 页面内 API | webview 内 `fetch("/api/ping")` → `200 {"build":…,"version":"0.1.4","busy":false,…}` |
| 关窗不中断 | 关闭窗口后后端进程（pid 40016）仍存活，带 token 请求 `/api/ping` 仍返回 200 |

### 已修正的原假设

1. **`remote.urls` 端口通配不是风险**——可用。真正的约束是：**应用命令必须在 `permissions/*.toml` 里用 `commands.allow` 声明**，否则报 `ping not allowed. Plugin not found`。16 个 IPC 成员 各需一条权限。
2. **WebView2 默认数据目录在本机不可写**（`os error 5`）。必须 `WebviewWindowBuilder::data_directory(<可写路径>)`；环境变量 `WEBVIEW2_USER_DATA_FOLDER` 不足以覆盖 Tauri 的选择。
3. **`uv run` 与 venv 解释器在本机只能写工作区**：家目录与系统 Temp 均写不进（`tempfile.gettempdir()` 会静默回退到 cwd）。因此 `FREEHAND_HOME` 与 WebView2 profile 都放在项目目录下。这是**本机环境限制**，不是 FreeHand 的问题，但部署时必须在目标机确认用户配置目录可写。

### 待做

16 个 IPC 成员逐条实现、拖拽 shim、通知窗口与音效、缩略图、`__terminal__`、菜单/单实例/窗口状态、打包与自动更新、四平台矩阵。

---

## 1. 工程结构

```
freehand-desktop/                     # Tauri v2 工程（Rust 壳，不含业务逻辑）
  src-tauri/
    Cargo.toml
    tauri.conf.json                   # 窗口、打包、updater、bundle
    capabilities/default.json         # IPC 权限；含 remote.urls 通配（见 §7 风险 R1）
    src/
      main.rs                         # 启动时序、单实例、窗口
      sidecar.rs                      # spawn/守护/重启 后端进程
      commands.rs                     # 16 个 IPC 成员 command/event
      notify.rs                       # 通知第二窗口
      sound.rs                        # 通知音（rodio，照搬 VOICES/CHIMES）
      tray.rs / menu.rs               # 菜单与窗口状态
    binaries/                         # sidecar 二进制（打包时放入）
  ui-shell/
    tauri-shim.js                     # 唯一新增的前端文件：定义 window.freehandDesktop
  src/                                # 复用上游 web/（打包时复制，不修改）
```

**硬约束**：`web/` 目录在打包时**从上游原样复制**，任何改动都只允许发生在 `ui-shell/tauri-shim.js` 与 Tauri 壳内。

---

## 2. IPC 契约（shim 必须逐字复刻）

上游 `desktop/preload.js` 通过 `contextBridge` 暴露 `window.freehandDesktop`。**shim 必须在 Tauri 中暴露完全相同的形状**，让 `app.js` 无感。

| 成员 | 类型 | Electron 实现 | Tauri 实现 |
|---|---|---|---|
| `platform` | 属性 | `process.platform` | **必须映射为 `darwin/win32/linux`**（`std::env::consts::OS` 给的是 `macos/windows/linux`，不映射会丢 `.desktop.mac` 与 84px 避让） |
| `pickFolder()` | invoke | `pick-folder` | `dialog` 插件的目录选择，返回路径或 `null` |
| `setShortcuts(keys)` | invoke | `set-shortcuts` | 重建菜单 accelerator；`keys` 结构逐字段对齐 |
| `saveAs(name)` | invoke | `save-as` | `dialog` 保存对话框 + 写文件，返回结果 |
| `restartService()` | invoke | `restart-service` | 调 `sidecar::restart()`，返回结果 |
| `checkUpdates()` | invoke | `check-updates` | `updater` 插件检查，返回结果形状对齐 |
| `saveUIState(changes)` | invoke | `save-ui-state` | 落盘 UI 状态 |
| `ackUIState(changes)` | invoke | `ack-ui-state` | 确认已应用 |
| `lastFolder()` | invoke | `last-folder` | 读上次工作目录 |
| `rememberFolder(folder)` | send | `folder` | 写上次工作目录（`null` 需原样保留语义） |
| `attention()` | send | `attention` | macOS Dock 举手 / Windows 任务栏闪烁 |
| `focus()` | send | `focus` | 窗口置前（`focusable:false` 的通知窗被点击时必须显式 `focus()`） |
| `notify(title, body, id, look)` | send | `notify` | 打开/更新通知第二窗口，`look = {ok, dark, lang}` |
| `pathFor(file)` | 同步函数 | `webUtils.getPathForFile` | **`WeakMap<File, string>`**，由拖拽 shim 填充（见 §4） |
| `thumbnailFor(file)` | 异步函数 | 取路径后 invoke `file-thumbnail` | 同上 + Rust 生成缩略图 |
| `onCommand(listener)` | 订阅 | `command` 事件（`name, value`） | `listen("command")`，回调签名一致 |

**校验**：每条 IPC 都必须做 origin 校验。Tauri 的 capability 只管"IPC 是否存在"，不管"谁在调用"，因此要自行实现：`label == "main"` 且 `webview.url()` 的 origin 等于允许的 loopback origin。

---

## 3. sidecar 集成

沿用上游 `daemon.py` 的契约，Rust 侧只需按同契约调用：

1. **spawn**：`freehand web --background`，`cwd = 上次文件夹`，`stdio = ["ignore","pipe","pipe"]`，**不注入任何环境变量**，45s 超时，stderr 只保留末 4000 字节。
2. **就绪**：读 stdout **首行** JSON，校验三件事——`http:` 协议、host 是 `127.0.0.1`、带 token。**没有 ping 轮询**。
3. **复用与替换**：`~/.freehand/web.json` + build hash。hash 相同则复用已有服务，不同则停掉旧的重启。
4. **存活检测**：每小时一次 `/api/ping`，连续 2 次失败触发重启：加 `inert` 遮罩 → 750ms 固定等待 → 重启 → 重新 `navigate` → 重放 `/api/workbench/state`。
5. **关窗不中断 turn**：服务故意比 app 活得久，应用退出时**不**杀后端。

---

## 4. 拖拽 shim（唯一必须动前端能力的部分）

Tauri 默认 `dragDropEnabled: true` 会吞掉 HTML5 `drop`，且 WebView 无法从 `File` 反推路径。方案：

1. 保持 `dragDropEnabled: true`，由 Rust 侧监听 `onDragDropEvent`，把 `Vec<PathBuf>` 通过事件送到 shim；
2. shim 在**捕获阶段**监听 `drop`：
   - 取出本次拖拽的路径队列；
   - 构造等长的 `File` 对象（`new File([], basename)`），用 `WeakMap<File,path>` 记录路径；
   - 用 `new DataTransfer()` + `items.add(file)` 合成一个 drop 事件并派发，使 `app.js` 原有的 drop 处理器拿到"带路径的 File"；
3. `pathFor(file)` 查 `WeakMap` 返回路径；`thumbnailFor` 同上再走 Rust。

**补充（来自桌面端调研的真实回归）**：`#file` 输入框（`<input type=file>`）产生的 `File` 同样没有路径，会让二进制附件掉进 `app.js` 的错误分支。shim 必须同时用捕获阶段拦截 `#attach` 的 change 事件，按同样方式补路径。

**验收**：拖入单个文件、多文件、文件夹、以及通过 `#attach` 选择二进制文件，四种情形的路径都能正确传给后端。

---

## 5. 窗口与体验

| 项 | 要求 | 已知坑 |
|---|---|---|
| 启动时序 | 先建隐藏窗口再 `navigate`；**`setup` 不能 await** | 零窗口时应用会直接退出 |
| 单实例 | 第二次启动唤起已有窗口 | 需 `tauri-plugin-single-instance` |
| 窗口状态 | 尺寸/位置持久化 | — |
| 菜单 | 与上游一致的菜单项与快捷键 | macOS 需 `Menu::set_as_windows_menu_for_nsapp`（⚠spike） |
| 拖拽区 | **只对 macOS 生效**：`-webkit-app-region` 规则全在 `.desktop.mac` 下 | Windows/Linux 保留系统标题栏即可；**不要**据此去关 `decorations`，否则做出拖不动的窗口 |
| 通知窗口 | 自绘第二窗口（非系统通知），`focusable:false`，点击后显式 `focus()` | Windows 上不能用系统通知替代，否则外观与上游不一致 |
| 通知音 | Rust 侧 `rodio` 照搬 `VOICES/CHIMES` | WKWebView 无 `autoplayPolicy` 等价配置，冷启动首声会被静默拒绝 |
| 缩略图 | `file-thumbnail` command | — |
| `__terminal__` | 后端需提供该子命令入口 | 否则 `terminal.js` 失效 |

---

## 6. 打包与更新

- **产物**：Windows（msi/nsis）、macOS（dmg，需签名与公证）、Linux（deb/AppImage）；
- **sidecar 打包**：作为 Tauri `externalBin` 放入，按目标三元组命名（`freehand-x86_64-pc-windows-msvc.exe`）；
- **更新**：`tauri-plugin-updater`，`latest.json` 平台键，**minisign** 签名；私钥只存在于 CI secrets；
- **两段式更新换算**：上游用 JS 的 `downloadAndInstall`，Tauri 侧改为 Rust command 驱动（下载 → 校验 → 安装 → 重启）；
- **防呆保留**：`release-updates.js` 里的三条检查要原样保留（版本单调、产物齐套、签名存在）；
- **开发态**：跳过更新检查，避免本地开发被 updater 打断；
- **CI**：`tauri-action` 四平台矩阵（Windows x64、macOS arm64/x64、Linux x64）。

---

## 7. Day-1 风险与 spike 清单

**R1 已实测通过（2026-12-03）**，结论与原始假设有两处不同，已按实测改写：

| 编号 | 风险 | 验证方式 | 结论 |
|---|---|---|---|
| R1 | `capabilities.remote.urls` 能否接受端口通配 `http://127.0.0.1:*`（后端每次 `bind(0)` 换端口） | 最小 Tauri v2 工程 + 随机端口本地页面调用 `invoke("ping")` | **通过**：远程 origin 被接受，`invoke` 返回 `pong`。**但应用命令必须在 `permissions/*.toml` 里显式声明**（`commands.allow = ["ping"]`），否则报 `ping not allowed. Plugin not found`。16 个 IPC 成员 各需一条权限。 |
| R1b | WebView2 默认数据目录（`%LOCALAPPDATA%`）是否可写 | 实测窗口创建 | **本机不可写**：`WebviewWindowBuilder::build()` 报 `os error 5`（拒绝访问）。必须用 `.data_directory(<可写路径>)` 显式指定。部署时需确认目标机用户配置目录可写，否则每个安装包都会在首启失败。 |
| R2 | `pathFor` 的路径注入能否被 `app.js` 原样接受 | 拖入文件看附件是否带路径 | 待验（前端调研结论：`dragDropEnabled:false` + 路径注册表比合成 drop 事件更稳） |
| R3 | 6 处 Tauri v2 API 未离线核实 | 最小工程实测 | 待验 |
| R4 | macOS 签名/公证证书 | 申请流程 | 未开始 |

**R1 的附带结论**：`WEBVIEW2_USER_DATA_FOLDER` 环境变量不足以覆盖 Tauri 的 webview 数据目录，必须走 builder 的 `data_directory()`。

---

## 8. 验收清单（可执行）

**A. 启动与生命周期**
1. 双击启动，窗口出现，URL 指向 `http://127.0.0.1:<port>/?token=…`；
2. 关闭窗口后，进行中的 turn 仍在后端继续（再开窗口能看到结果）；
3. 关闭再启动，复用同一后端（`web.json` 未变，端口未变）；
4. 改动后端 build hash 后启动，旧服务被替换；
5. 手动杀掉后端进程，60s 内自动重启并重放状态；
6. 二次启动唤起已有窗口，不产生第二个实例。

**B. IPC 13 项**：逐条调用并断言返回值形状与上游一致。

**C. 前端能力**
7. 拖入单个文件 / 多个文件 / 文件夹 / `#attach` 选二进制，路径都正确；
8. 粘贴图片、剪贴板文本正常；
9. 通知窗口出现、点击置前、音效播放；
10. 外部链接在系统浏览器打开；
11. 文件预览正常。

**D. 浏览器场景零改动**
12. `freehand web` + 原版 `web/`（未修改）能完整运行；
13. 打包产物中 `web/` 的文件 SHA256 与上游一致。

**E. 打包与更新**
14. 安装包可安装、可卸载；
15. 旧版本检测到新版本、下载、签名校验、安装、重启成功；
16. 篡改产物后更新被拒绝。

**F. 平台矩阵**：Windows 全项；macOS 需额外验签名/公证与 Dock 行为；Linux 需验 WebKitGTK 依赖。

---

## 9. 实施顺序

1. **Day-1 spike**：R1、R2、R3（不通过就不进入下一步）；
2. 最小可运行：窗口 + sidecar 启动 + 加载 loopback URL；
3. IPC 13 项依次实现并逐项冒烟；
4. 拖拽 shim 与 `#attach` 补丁；
5. 通知窗口、音效、缩略图、`__terminal__`；
6. 菜单、快捷键、窗口状态、单实例；
7. 打包与更新流水线；
8. 四平台矩阵验收。

---

## 10. 工作量

| 阶段 | 人日 |
|---|---|
| Day-1 spike | 2–3 |
| 最小可运行 | 2–3 |
| IPC 13 项 | 3–4 |
| 拖拽 shim | 2–3 |
| 通知/音效/缩略图 | 3–4 |
| 菜单/单实例/窗口状态 | 2–3 |
| 打包与更新 | 4–6 |
| 平台验收 | 3–5 |
| **合计** | **21–31** |
