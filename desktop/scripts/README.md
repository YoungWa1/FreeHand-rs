# Phase 0 验收脚本

把 `docs/11-acceptance.md` §4 的 `P0-*` 判据变成一条命令。能自动判的自动判，需要人看的**明确标 MANUAL 并说明原因**，绝不用“跑通了”代替断言。

```powershell
cd E:\Agent\freehand-rs\desktop
pwsh -File scripts\verify-phase0.ps1
```

输出现场（每条一行）：

```
PASS P0-BE-03  cookie ping 200 with build/version/busy/pid (pid 42012)
FAIL P0-IPC-06  checkUpdates() returned available,version without the upstream 'message' field
SKIP P0-SH-01  another shell instance owns the window; pass -TakeOverShell (...)
MANUAL P0-IPC-02  pickFolder opens a native directory dialog; ...
...
15 passed, 3 failed, 18 manual
```

任一 `FAIL` 时退出码为 `1`。证据落在 `verify-out/`：每个编号一份 `<编号>.json`，一份 `summary.json`，一份 `transcript.txt`（与屏幕逐行一致）。

---

## 1. 跑之前

| 依赖 | 这里用的值 | 说明 |
|---|---|---|
| PowerShell 7 | `pwsh`（7.6+） | 用了 `HttpClient` 与 `ClientWebSocket`，Windows PowerShell 5.1 不行 |
| 后端 | `E:\Agent\FreeHand\.venv\Scripts\freehand.exe` | 不用 `uv run`：本机 `uv` 只允许写工作区 |
| 后端 HOME | `E:\Agent\freehand-rs\desktop\.freehand-home` | 与桌面壳默认值一致 |
| 桌面壳 | `src-tauri\target\debug\freehand-desktop.exe` | 脚本**不编译**；没有就先 `pwsh -File build.ps1 build` |
| WebView2 | 已安装 Runtime（本机 158.0.4370.45） | 壳窗口靠它 |
| Git for Windows | `C:\Program Files\Git\bin\bash.exe` | `P0-BE-05` 要真实 bash |

脚本**不联网**（只打 `127.0.0.1`）、**不调用真实模型 API**、不编译。

## 2. 参数

| 参数 | 默认 | 作用 |
|---|---|---|
| `-KeepService` | 关 | 跑完保留后端（默认按 `web.json` 的 pid 停掉本次启动的那个） |
| `-KeepWindow` | 关 | 跑完不关壳窗口 |
| `-TakeOverShell` | 关 | 允许替换已在运行的 `freehand-desktop`。**默认拒绝**，因为本机常有另一路 `cargo run` 占着同一个窗口与 `.webview-data` profile |
| `-SkipBackend` | 关 | 复用 `web.json` 指向的服务（`P0-BE-01` 记 SKIP） |
| `-SkipShell` | 关 | 只跑 `P0-BE-*` 与 `P0-FE-01` |
| `-SkipRestart` | 关 | 跳过 `P0-IPC-05`（会替换服务，扰动本次运行） |
| `-CdpTimeoutSec` / `-HttpTimeoutSec` | 40 / 10 | 单次 CDP / HTTP 超时 |

典型用法：

```powershell
# 完整验收（独占窗口）
pwsh -File scripts\verify-phase0.ps1 -TakeOverShell

# 另一个会话正开着壳时：只验后端与前端，不打扰它
pwsh -File scripts\verify-phase0.ps1 -SkipShell -KeepService

# 只想看结论，不想动服务
pwsh -File scripts\verify-phase0.ps1 -KeepService -SkipRestart
```

## 3. 怎么判的（判据 → 代码）

脚本只用三种取证方式，都来自运行现场，不写死期望值：

1. **进程/文件证据**：进程表、`web.json`、`desktop-state.json`、`web.log`；
2. **loopback HTTP**：自己发请求，看真实状态码/字节；
3. **CDP**：给壳的 WebView2 开一个**本地调试端口**（`--remote-debugging-port`，随机端口），在**真实页面**里执行 JS。这样 `fetch("/api/ping")`、`window.freehandDesktop.*` 都是页面里真的调用，不是模拟。

证据文件里都带原始返回，便于复算。

### 3.1 后端（`P0-BE-*`）

| 判据 | 代码 | 判定 |
|---|---|---|
| `P0-BE-01` | `Start-Backend` → `Test-BE01` | `freehand web --background` 退出码 0、stdout 首行是 JSON、`url` 是 loopback、`token` 与 `web.json` 一致、`build`/`version` 可解析 |
| `P0-BE-02` | `Test-BE02` | `GET /?token=…` → 303 + `Set-Cookie`；随后 `GET /` 带 cookie → 200 且 `<title>Freehand</title>` |
| `P0-BE-03` | `Test-BE03` | 带 cookie `GET /api/ping` → 200，JSON 含 `build/version/busy/pid` |
| `P0-BE-04` | `Test-BE04` | **不带** cookie `GET /api/ping` → 403（不是 401、不是 500） |
| `P0-BE-05` | `Test-BE05` | 用 `.venv` 的 python 调 `freehand.runtime.wincompat.find_bash()`，按 `[shell,"-lc",cmd]` + `popen_kwargs()` 执行——与 `agent.tool_bash` 同一条路径——断言输出 `42\|中文`；有 WSL 发行版时再与 Linux 同命令逐字节对比 |

### 3.2 壳（`P0-SH-*`）

| 判据 | 代码 | 判定 |
|---|---|---|
| `P0-SH-01` | `Start-Shell` + `Wait-ShellReady` + `Test-SH01` | CDP 页面 `document.title === "Freehand"`，`location` 的 host:port 与 `web.json` 一致；同时记进程 `MainWindowTitle` |
| `P0-SH-02` | `Test-SH02` | 页面里 `fetch("/api/ping")` → 200，且 `build`、`pid` 与 daemon 的 `web.json` **相等**（证明是真数据，不是占位） |
| `P0-SH-03` | `Test-SH03`（`Stop-Shell` 结束壳进程树） | 关窗前记录 pid，结束壳后 `GET /api/ping` 仍 200 且 pid 不变 |

### 3.3 IPC（`P0-IPC-*`，只做无需人工交互的部分）

| 判据 | 代码 | 判定 |
|---|---|---|
| `P0-IPC-01` | `Test-IPC01` | `platform` ∈ `darwin/win32/linux`（且本机为 `win32`，不是 `windows`） |
| `P0-IPC-05` | `Test-IPC05` | `restartService()` 返回 `ok:true`；60s 内 `/api/ping` 的 pid 变化。**失败时附带诊断**：`web --stop` 是否真的是有效子命令 |
| `P0-IPC-06` | `Test-IPC06` | `checkUpdates()` 必须回对象且含非空 `message`——上游 `desktop/main.js` 的**每条**返回路径都是 `{message}`，页面 `workbench.js` 用 `toast(result.message)` 显示 |
| `P0-IPC-07` | `Test-IPC07` | `saveUIState({verify:"phase0"})` 返回 `ok:true`，且 `desktop-state.json` 真含 `verify:"phase0"` |
| `P0-IPC-08` | `Test-IPC08` | `ackUIState()` 返回 `ok:true`，且文件内容与 mtime **都没变**（不重复落盘） |
| `P0-IPC-09` | `Test-IPC09` | 先把 `desktop-state.json` 清成 `{}`（壳自己的页面探针会写 `folder`，不清就没法验“首次为 null”），`lastFolder()` → `null` |
| `P0-IPC-10` | `Test-IPC10` | `rememberFolder("E:\verify-out\folder")` → `lastFolder()` 同值；`rememberFolder(null)` → `lastFolder()` 为 `null` |
| `P0-IPC-12` | `Test-IPC12` | `notify(...)` 后 CDP target 数增加（出现第二个窗口）。**点击置前**见 MANUAL |
| `P0-IPC-13` | `Test-IPC13` | `pathFor`/`thumbnailFor`/`onCommand` 都是 function，`pathFor(null) === ""`。真实拖拽路径与 `onCommand` 收到 `(name,value)` 见 MANUAL |

### 3.4 前端零改动（`P0-FE-01`）

`Test-FE01`。上游目录是 `E:\Agent\FreeHand\src\freehand\web`（`server.STATIC` 的来源），取 `.html/.js/.css/.svg` 共 23 个文件。

- 若桌面工程里存在打包副本（`web/`、`src\web`、`src-tauri\web`、`ui-shell\web`）：逐个 SHA256 对比，且不得有上游没有的多余文件；
- 若还没有副本（当前 `bundle.active=false`，壳直接加载后端 URL，`web/` 不进安装包）：退而证明**服务端分发出去的字节与上游文件逐一相同**——其余文件逐字节 SHA256，`index.html` 因为 `themed()` 会插 `data-theme`，按三种候选字节（原样 / dark / light）比对。同时确认工程里没有任何 `web/` 副本，即没有任何被改过的前端文件。

结论行会写明是哪一路：`no packaged web/ yet; all 23 served files are byte-identical to upstream`。

## 4. MANUAL 清单（需要人看，不是通过）

脚本每次都会打印，`summary.json` 也有 `manual_criteria`。原因都在行内：

| 编号 | 为什么不能自动 |
|---|---|
| `P0-IPC-02` | `pickFolder` 弹系统目录框，要人选、要人取消 |
| `P0-IPC-03` | `setShortcuts` 只能证返回 `{"ok":true}`；“按一下真的触发”要真按键（`menu.rs` 目前是空桩） |
| `P0-IPC-04` | `saveAs` 弹保存框，要人选路径 |
| `P0-IPC-11` | `attention()/focus()` 调用不报错可自动，但任务栏闪烁/窗口置前是肉眼 |
| `P0-IPC-12` | 窗口是否出现已自动判；**点击通知卡把窗口置前**要鼠标 |
| `P0-IPC-13` | 类型已自动判；**真实拖拽/#attach 的路径注入** 与 `onCommand` 收到事件要有真拖拽/菜单（`drag.rs`、`menu.rs` 目前是空桩） |
| `P0-DR-01…05` | 拖拽单文件 / 多文件 / 文件夹 / `#attach` 二进制 / 粘贴图片 |
| `P0-PK-01…04` | 安装/卸载、更新 feed、篡改拒绝、开发态更新——都要打包产物 |
| `P0-SH-04…06` | 二次启动单实例、build hash 替换、kill 后端后 60s 重启；都是独立的人为运行，本轮范围外 |

## 5. 可复现性

- 每次运行会**重置并备份** `desktop-state.json`（备份在 `verify-out/desktop-state.backup.json`，结束时恢复），所以 `P0-IPC-09` 的“首次为 null”每次成立；
- CDP 端口每次随机选空闲端口，避免和上次的壳打架；
- 启动壳前用 `taskkill /F /T` 结束**已有**实例的**进程树**（只在 `-TakeOverShell` 时）；不杀会留下 6 个 `msedgewebview2` 子进程，它们占着 `.webview-data` profile，会让下一次启动**没有调试端口**——这正是本脚本踩过的坑；
- 结束走 `taskkill /T`，收尾按 `web.json` 的 pid 停后端；
- 同一台机器连续跑，结论一致（只有端口/pid 变）。

## 6. 已知与文档措辞不符处（不是脚本放宽，是记下来）

1. **`P0-BE-01`**：文档说首行 JSON 含 `url/token/build/version`；上游 `daemon.ensure()` 实际返回 `{url, version, reused, stale}`——`token` 在 `url` 里，`build` 在 `web.json` 里。脚本按“四项都可解析且互相一致”判 PASS，并在证据 `shape_deviation` 里写明差异。
2. **`P0-BE-02`**：文档写“200”；上游对带 token 的 `/` 返回 **303 + Set-Cookie**，页面是随后那个 `GET /` 的 200。脚本两步都验，证据里记原始状态码。
3. **`P0-FE-01`**：当前没有打包产物，脚本用“服务端分发字节 == 上游文件”作等价取证，并在结论行明说 `no packaged web/ yet`。等 `bundle.active=true` 后，脚本会自动走“打包副本逐文件 SHA256”那一路，无需改。
4. **`web --stop` 不存在**：`freehand web --stop` 报 `unrecognized arguments: --stop`（exit 2）。所以 `restartService()` 停不掉旧服务（`P0-IPC-05` FAIL 的根因），脚本收尾也改成按 pid 停。

## 7. 当前实测结论（2026-12-03，本机）

```
15 passed, 3 failed, 18 manual
```

失败的三条都是真实的契约不符，不是脚本问题：

- `P0-IPC-05`：`restartService()` 用 `web --stop`，而该子命令不存在 → pid 不变；
- `P0-IPC-06`：`checkUpdates()` 回 `{available,version}`，缺上游的 `message`，页面 toast 会显示空；
- `P0-IPC-12`：`notify.rs` 是空实现，返回 `{"ok":true}` 但不建通知窗口。

## 8. 目录

```
scripts/
  verify-phase0.ps1   # 就是这个脚本
  README.md           # 本文件
verify-out/           # 每次运行重建（*.json 会先删）
  P0-BE-01.json …     # 每条判据的原始证据
  summary.json        # 汇总 + rows + manual_criteria + 环境
  transcript.txt      # 屏幕输出的逐行副本
  be05-probe.py       # P0-BE-05 用的小探针
  desktop-state.backup.json
```

