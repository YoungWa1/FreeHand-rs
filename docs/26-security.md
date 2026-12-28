# 26 · 安全模型（用户向）

这份文档面向**使用** Freehand 的人，回答"它能做什么、不能做什么、边界在哪里、我该信任什么"。它描述的是本仓库
当前实现（0.1.6 等价移植）的实际行为，与源码一一对应；发现与描述不符请按仓库 issue 流程报告。

> 一句话：**Freehand 是一个以你的权限在本机运行的编码代理。它没有沙箱，也没有逐条命令确认提示**——这是上游的
> 设计选择。要不要给模型这么大的权限，由你决定；处理不信任的代码请在容器或虚拟机里使用 Freehand。

---

## 1. 模型能做什么

- **命令以你的身份运行。** 模型只有一个工具：`bash`。它在会话工作目录里以你的账户执行命令，能读写你有权限的
  任何文件、访问网络、使用你的凭据（SSH key、git、云 CLI）。没有沙箱、没有审批弹窗——终端、浏览器和 headless
  运行都一样。
- **hooks 由你配置，不从仓库加载。** 生命周期钩子（`on_session_start`、`pre_bash`、`post_bash`、`post_turn`）
  只来自 `~/.freehand/config.json`；仓库不能添加或修改钩子。`pre_bash` 非零退出可以拒绝一条命令。钩子与其它
  命令同权限，配置钩子等于信任它的代码。
- **环境变量默认剔除密钥类变量（2026-12-24，IT-10）**：bash 工具默认丢弃名称匹配 `*KEY*`、`*SECRET*`、`*TOKEN*` 的环境变量（`freehand-agent/src/bash.rs::filter_env`；`docs/18` L-108）；需要完整继承时在 `config.json` 的 `shell_environment_policy` 显式设 `"ignore_default_excludes": true`。也可用 `inherit` / `exclude` / `include_only` 精确控制。工具自己会注入 `FREEHAND_SESSION`，不受策略影响。；此外 bash 工具结果中出现这些环境变量的值默认替换为 `[redacted]`（`docs/18` L-110）。
- **仓库内容是不可信输入。**
  - `AGENTS.md`（以及项目 skills、项目自定义命令）**只在已信任的文件夹里**加载进首条消息。第一次在某文件夹
    开始会话会询问是否信任（web 侧为 `needs_trust` 的 409 + 显式 `/api/trust`；headless/`doctor` 这类未信任场景
    直接不加载，并提示先运行一次交互式 `freehand` 确认）；
  - 打开/列出文件夹不会执行仓库里的任何东西：`@` 提及与快照用的 `git` 调用带 `core.fsmonitor=false`，不会让
    仓库的 `.git/config` 指定命令；
  - 工作台的 Git 面板同样不信任仓库配置：所有 Git 调用用最高优先级的环境配置覆盖 `core.hooksPath`（指向不可作为
    目录的可执行文件路径）、清空 `credential.helper`、禁用 `protocol.ext.allow`、关闭 commit/tag 签名，并把仓库
    自定义的 filter clean/smudge/process、merge driver 置为不做事的失败命令且 `required=false`；工作台的提交也不
    运行 `pre-commit`/`post-commit` hooks。仓库自定义的 `core.sshCommand`、`gpg.program` 不会被执行；需要标准
    SSH 认证时使用系统默认 `ssh`。这防止“点 Commit/Merge 就运行仓库自带命令”，不改变用户全局 Git 配置。
    覆盖范围是工作台实际执行的 Git 动作（status/log/remote/branch/stash list/commit/push/merge/switch/worktree/fetch/pull）；
    工作台当前不调用 `git diff` 与 `git submodule`，所以 `diff.*.textconv`、`diff.external`、`submodule.*.update`
    不在覆盖内；将来增加这类动作时要同步扩展 `workbench/mod.rs::git_isolation_env` 的覆盖列表。
  - 但模型仍然会读取它要求的文件与命令输出，恶意文件或网页内容可以尝试提示注入（prompt injection）。在没有
    沙箱的前提下，被策反的模型能做的事与一条命令能做的事相同。
- **MCP 服务器由你配置。** 来自你的 `config.json`（或 `freehand mcp add`），绝不从仓库读取；MCP 工具调用与普通
  命令同权限。

## 2. 工作目录、快照与 `/undo`

- `/undo`、`/rewind`、`/diff` 基于每个工作目录的私有 git 快照仓库（`~/.freehand/snapshots/<name>-<hash>`），对
  同一工作目录的并发会话用跨进程锁协调。
- **`/undo` 是便利，不是备份**：`.gitignore` 排除的文件、超过 1 MB 的文件、依赖与缓存目录（`node_modules`、
  `.venv` 等）、工作目录之外的文件、以及已经通过网络发出的内容，都不在恢复范围内。

## 3. 凭据与小文件权限

- **保存位置**：`~/.freehand/auth.json`（ChatGPT 登录状态与保存的 API key）。会话、日志、trace 在 `~/.freehand/`
  下，均为**明文**，包含模型看到的一切（包括命令打印出的任何密钥）；它们的安全性靠目录/文件权限，不靠加密。
- **凭据加密（2026-12-18，R3；CLI 默认关闭，桌面打包版默认开启（2026-12-24，IT-10，`docs/18` L-109））**：`FREEHAND_ENCRYPT_AUTH=1` 时，Windows 上 `auth.json` 的密钥字段（`api_keys` 的值，账号的 `access_token`/`refresh_token`/`id_token`）在**保存时**用 **DPAPI**（当前用户范围）密封为 `dpapi:v1:<base64>`；读取**始终**同时接受密封值与旧明文（旧文件照常可用，开启后下次保存即迁移）；非 Windows 平台原样（0600 权限）。**CLI 默认关闭**是为了保持 `auth.json` 与上游/Python 运行时的字节契约（`docs/18` L-79）；**桌面打包版启动本地服务时默认设 `FREEHAND_ENCRYPT_AUTH=1`**（`desktop/src/main.ts`，显式设 `0` 可关闭）；开启后 Python 端读不了密封值，跨运行时共享同一 `auth.json` 时应关闭。**所有保存入口统一接入**（CLI `Store`、ChatGPT token 刷新、Web `AuthStore`、工作台 `set_api_key`）：设置 `FREEHAND_ENCRYPT_AUTH=1` 或目标文件已是封套时，新写入的凭据都密封；后续进程即使没带环境变量也不会把已密封文件降级成明文。DPAPI 失败会拒绝写入，而不是静默退回明文；无法解封的封套不会被当作 token/key 发送。实现：`freehand_core::secrets`。
- **调用追踪保留期（2026-12-18，R6）**：`$FREEHAND_HOME/trace/<session>` 默认保留 14 天、总大小上限 512 MiB，每次打开新 trace 时自动清理（`FREEHAND_TRACE_KEEP_DAYS` / `FREEHAND_TRACE_KEEP_BYTES` 可调，`0` 关闭对应限制）；`freehand-rs --clear-trace` 一键清空 `$FREEHAND_HOME/trace`。清理在取得目标锁之后进行，永不删除当前 trace；仍持有 `calltrace.lock` 的活跃 trace 不参与淘汰。追踪内容仍是明文（含完整请求/响应），这两项只限制留存，不加密。
- **文件权限**：
  - Unix：`auth.json` 所在目录 0700、文件 0600，写入走临时文件 → `fsync` → `rename`；
  - Windows：用 `icacls` 移除继承，只授予当前用户、SYSTEM、Administrators（目录带 `(OI)(CI)` 继承），其它用户
    不可读。
- **界面回显**：设置接口返回已存凭据时永不回传明文 key（仅名称/存在性）；`web.log` 把 query 里的 `ticket=` 值打码；
  调用追踪（call trace）不记录请求头。命令本身以你的权限运行，因此它**能**读到 `auth.json`。
- **第三方运行时**：GitHub Copilot 的登录状态由官方运行时管理，Freehand 只保存不含凭据的 `copilot-status.json`。

## 4. 本地 Web 服务（`freehand web`）

- **0.1.6 加固（2026-12-21 升级）**：API/Anthropic SDK/HTTP MCP 不再跟随 3xx 重定向（防止把 Bearer/Auth 头转发到重定向目标）；自定义 `api_base` 只继承该 provider 自己的环境变量；选中的 API key 去首尾空白并校验 ASCII 可打印，非法值以 `Invalid API key for <env>; check the value for unexpected characters.` 拒绝且不重试；本地图片只能来自工作目录、临时目录或 `$HOME/images`，校验 PNG/JPEG/GIF/WEBP 完整帧结构，冻结进会话 `image-blobs` 前校验大小（20MB/张、8 张/消息）；git 只读面板禁用仓库 hooks/filters、push 使用显式 refspec 并校验确认目标与 remote/分支名（拒绝 `-` 开头）；快照恢复/清理走 `safepath` 拒绝符号链接与 Windows reparse point 穿越，checkout 使用 `:(literal)`；长命令期间 Anthropic cache keep-alive 为可关闭、受成本上限约束的独立请求。详见 `docs/audit/upstream-update-0.1.6.md` 与 `docs/18` L-93。
-
- **只监听环回** `127.0.0.1:<随机端口>`；终端/桌面壳打印的地址带一次性 `token`。页面从地址栏拿到 token 后存入
  该 origin 的存储并改用 `Authorization: Bearer`。运行期间**谁知道这个地址谁就能以你的权限执行命令**。
- **写请求四重校验**（顺序固定）：`Host` 必须是本机这个端口的 `127.0.0.1:<port>`/`localhost:<port>` → `Origin`
  （若存在）必须是同一本机 origin → `Content-Type` 去掉 `;` 后严格等于 `application/json` → `Bearer` token 与
  服务端 token 常量时间比较。被拒的 POST 不读请求体并直接关闭连接（防请求走私式的复用）。
- **GET 的 ticket 是路径作用域**：图片/文件等只读资源可带 `?ticket=`。ticket 绑定一个路径前缀：页面拿到的
  `asset_ticket` 作用域是 `/api/sessions/<sid>/`，只放行该会话下的 `images`、`queued-images`、`file`、`pdf`、`events`
  五类 GET（与上游 `TICKET_ROUTES` 一致），不能跨会话、不能读设置或执行写请求；模型图标等公共品牌资源可匿名读取（仍需正确 Host）。ticket 有过期时间。
- **静态文件**是启动时的快照，只服务 4 种后缀（html/js/css/svg）；`index.html` 只在 `/`，`GET /index.html` 是 404。
- **文件访问**：`file`、`file-info`、`file-preview`、`download` 先做与 Python `Path.resolve()` 等价的解析
  （展开 `..`、跟随符号链接、去掉 Windows 的 `\?\` 前缀），再要求结果位于**会话工作目录、会话目录或临时目录**
  之内；越界一律 404（不泄露"存在但无权"）。图片必须通过魔数检查。符号链接指向根外同样被拒。
- **HTML 预览在独立 origin**：模型写出的 `.html` 不在应用 origin 上打开，而是在另一个随机环回端口、带 grant
  片段路径的只读服务上；它只服务授予目录内、允许后缀的资产，校验 `Host`，对最终路径 `canonicalize` 后要求
  位于授予目录内，并附带 `Content-Security-Policy: sandbox allow-scripts; default-src 'none'; …`（无
  `allow-same-origin`，即脚本运行在不透明 origin 中）、`X-Content-Type-Options: nosniff`、`Referrer-Policy: no-referrer`。
  预览源按连接起线程并限制并发（32），超限回 503。
- **页面渲染**：Markdown 先整体转义再加少量标签；链接只接受 `http(s)`，本地路径是经服务端校验的按钮；页面 CSP 为
  `default-src 'self'`、`frame-ancestors 'none'`。
- **会话首连不留空洞（2026-12-18）**：`GET /api/sessions/<sid>` 的 `history` 与 `seq` 在同一 emit 边界取得；页面用 `EventSource?after=seq` 接流，快照之后产生的事件由服务端回放。重连沿用 `Last-Event-ID`，超出回放窗口则重新加载历史；首连在 `hello` 前失败也会进入重连监控。
- **模型发现的出站边界（2026-12-18）**：所有带凭据的模型发现（OpenAI-compatible、Anthropic、ChatGPT Plan）共用同一个客户端构造：只允许 `http(s)`，拒绝链路本地/云元数据等目标，解析结果固定（防 DNS rebinding），且不跟随任何重定向。ChatGPT Plan token 只对官方 `https://api.openai.com/v1` 生效；`auth:"chatgpt"` 配非官方 `api_base` 会在高级设置校验时拒绝。自定义的公网 `api_base`（你自己的网关）仍会收到你为它保存的 Anthropic / OpenAI-compatible key——这是自定义网关功能本身；上述边界只保证凭据不会被发往回环/保留网段、链路本地/元数据地址或重定向目标。
- **导出 HTML**：会话文本的 Markdown 普通链接和 `<…>` 自动链接都经过同一 scheme 白名单（`http/https/mailto/本地 file:`）；`javascript:`、`data:text/html` 等不会成为可点击链接，`file://host/...` 与 UNC 形态被拒绝。

## 5. 桌面壳（Electron + TypeScript）

> 2026-12-23 起桌面壳由 Tauri v2 迁回 Electron + TypeScript（`desktop/src/*.ts` → `dist/*.js`）；Tauri 壳与
> `freehand-desktop-core` crate 已删除。以下为当前 Electron 壳的安全边界（历史 Tauri 说明见 git 历史）。

- **窗口与导航**：主窗口 `BrowserWindow` 使用 `preload: dist/preload.js`（编译后 JS）、`contextIsolation: true`、
  `sandbox: true`、`nodeIntegration: false`。只加载本地服务页面 `http://127.0.0.1:<port>/?token=…`；
  `will-navigate` 拒绝跳到服务 origin 之外的地址（外部 http/https 交系统浏览器打开），`setWindowOpenHandler`
  拒绝新窗口并只对外部链接调用 `shell.openExternal`。开发模式（`!app.isPackaged`）才启用内存中的界面覆盖协议。
- **IPC 调用方守卫**：主进程只用 `trusted(event)` —— `event.sender === win.webContents` 且 `senderFrame.url` 的
  origin 等于当前服务 origin —— 校验页面发来的 `ipcMain.handle/on` 调用；不匹配一律拒绝（`assertTrusted` / 静默丢弃）。
  通知卡（独立 `notice` 窗口、`notice-preload.js`）只可上报尺寸/指针/点击，点击后由主进程唤起主窗口；其它窗口不能调用壳命令。
- **页面桥白名单**：preload 只通过 `contextBridge.exposeInMainWorld("freehandDesktop", …)` 暴露
  `platform / pickFolder / setShortcuts / saveAs / restartService / checkUpdates / installUpdate / saveUIState /
  ackUIState / lastFolder / rememberFolder / attention / focus / notify / pathFor / thumbnailFor / onCommand`；
  `pathFor/thumbnailFor` 用 Electron `webUtils.getPathForFile` 取路径（页面拿不到 Node 能力），`installUpdate` 不接收调用方 URL，
  只安装主进程已核对过的 feed 资产；页面语言变化经 `MutationObserver` 以 `language` IPC 上报，用于菜单双语。
- **页面 CSP**：页面由本机服务提供，普通页面沿用上游 `CSP`（`default-src self`，外链图片仅 Google favicon，
  frame 仅回环 HTML 预览）；服务端保留 `CSP_DESKTOP`（`GET /?desktop=1`）仅作为兼容分支，不再需要 Tauri IPC 协议。
- **状态与数据**：桌面状态 `desktop-state.json` 与草稿恢复 `draft-recovery.json` 位于
  `$LOCALAPPDATA%\FreeHand-rs\.freehand-home`（开发态为仓库 `.freehand-home`），Electron 自身缓存放在同一 home 的
  `.electron`；卸载保留 `.freehand-home` 里的会话/凭据/草稿，只清缓存、安装目录与日志。
- **更新**：桌面壳读取更新 feed 的优先级为 `FREEHAND_UPDATE_FEED`（本地路径或 URL）→ `$FREEHAND_HOME/update-feed.json`
  → **本项目 GitHub 最新 Release**（`https://api.github.com/repos/YoungWa1/FreeHand-rs/releases/latest`，菜单“检查更新…”与
  设置页默认走这里）。GitHub 路径只取 Windows 的 `*setup.exe`（其它平台取 `.dmg/.pkg/.deb/.AppImage`）资产，并携带该资产的
  `digest`（`sha256:…`）作为校验值。启动约 15 秒后静默检查（设置项 `freehand.autoCheckUpdates` 默认开启，关闭后不发请求）。
- **未签名/签名更新的边界**：
  - 发布带 `update-manifest.json` + `.sig` 时，打包态用内嵌 `RELEASE_UPDATE_PUBKEY_HEX`（32 字节 ed25519 公钥；打包门禁禁止
    空值/开发占位公钥）验签并要求清单版本更新；开发态可用 `FREEHAND_UPDATE_PUBKEY` 覆盖。
  - 没有签名清单时（例如用户要求“不要签名”的 0.1.6.12/0.1.6.13 发布），回退到 Release API 资产 `sha256`（必须是 64 位 hex）；
    自动检查与后台下载同样适用此回退；**签名清单和 Release 资产 SHA-256 两者都没有时拒绝自动下载/安装**。
  - **安装包本身没有 Authenticode 代码签名**（没有证书，发布流程也不加签名步骤）：Windows SmartScreen 首次运行会提示
    「Windows 已保护你的电脑」；请先核对 `sha256`（Release 页 / `dist\installer\version.json`）与下载的 `.exe` 一致再安装。
  - 远端 URL 只允许本项目 Release 资产（`https://github.com/YoungWa1/FreeHand-rs/releases/download/…`，拒绝 `..`/空段/
    编码穿越）；其它远端 URL 与本地路径安装器必须设置 `FREEHAND_ALLOW_UNSIGNED_UPDATE=1`。本地安装器还必须是临时目录或
    home 的 `updates` 目录内扩展名为 `.exe/.msi/.dmg/.pkg/.deb/.AppImage` 的已存在文件（`installerPathAllowed`）。
  - 下载先写到私有临时目录（`freehand-update-<pid>-…` 或 `home/updates`），20 秒无增长即终止并续传，HTTP 416 时删残片重下；
    校验不符立即删除并拒绝；下载完成后记为 `pendingUpdate`，重启提示确认后才启动安装器。安装器启动前先停本地服务并等待退出。
  - 安装器以管理员权限（UAC）**静默**运行（`Start-Process -Verb RunAs -ArgumentList '/S'`）：不弹安装向导，也不弹“卸载旧版/覆盖安装”询问，静默升级直接结束占用进程后覆盖安装（`installer.nsi` 的 `IfSilent silent_upgrade`）；静默安装成功后由 `.onInstSuccess` 经 explorer 以登录用户身份重新打开应用。取消 UAC 时安装器不启动，已下载的 update 保留待下次重试。
- **冒烟钩子**：Electron 的 `FREEHAND_DESKTOP_SMOKE=1` 使用临时 userData/home，加载页面后输出结构化报告并退出，不写用户数据。

## 6. `freehand update` 与原生二进制自更新

- 默认行为与上游一致：有 `uv-receipt.toml`/`pipx_metadata.json` 时调用对应安装器升级；从源码 checkout 运行则提示
  `git pull`；否则回退 `python -m pip install --upgrade --force-reinstall …`。
- 设置环境变量 **`FREEHAND_UPDATE_MANIFEST`**（本地路径或 `https://` URL）时启用**原生二进制更新**。远端只接受 HTTPS，`http://` 直接拒绝；下载客户端不跟随任何重定向（包括 HTTPS→HTTP 降级），临时文件使用 `create_new` 唯一命名并在 rename 前 `fsync`。桌面自动更新下载每 20 秒无字节增长即终止并续传重试（覆盖 TLS/代理隧道卡死），每轮 300 秒硬上限，按 GitHub 资产大小识别完整文件；续传被服务器以 HTTP 416/不支持 Range 拒绝（curl exit 33）时删除残片从头重下，不再反复续传；下载期间界面显示进度状态，失败显示原因并恢复按钮：
  1. 读取 `sha256sum` 格式清单（`<64 位十六进制>  <资产文件名>`，支持 `#` 注释与二进制模式的 `*` 前缀；格式不对
     立即报错并指出行号）；
  2. 按当前平台选择资产名（优先 `freehand-<target-triple>[.exe]`，回退 `freehand[.exe]`），没有匹配项则报错并列出
     找过的名字；
  3. 下载/读取资产（上限 512 MiB），**对完整字节计算 SHA-256 并与清单比对**；不一致时拒绝安装，原可执行文件
     一个字节都不动；
  4. 替换采用两步 rename：先把当前可执行文件改名为 `.<name>.old-<pid>`，再把校验过的文件改名到位；第二步失败就
     改回去。旧镜像在进程退出后 best-effort 删除（Windows 运行中的旧镜像删不掉，留给下次清理）。
- **信任边界**：清单与资产本身的真实性取决于你从哪里拿到这个清单（HTTPS 或受控的本地文件）。这条
  `FREEHAND_UPDATE_MANIFEST` 原生路径**没有内建的签名验证**。
- **桌面壳更新链的 ed25519 签名（2026-12-18，R2；2026-12-23 起签名清单为可选，2026-12-24 IT-2 收紧）**：发布物在安装器旁附
  `update-manifest.json`（版本 + 资产 SHA-256）与分离式签名 `update-manifest.json.sig`（hex）时，桌面壳用内嵌公钥
  （`update_pubkey`，`FREEHAND_UPDATE_PUBKEY` 可覆盖，仅测试/本地 feed）验签清单，并用清单里的 SHA-256 校验下载的安装器；
  没有签名清单的更新**不会自动下载或自动安装**：只有用户在手动“检查更新”中显式确认“安装未签名更新”后，才按 Release feed 的
  `sha256`（Release API 的资产 digest）校验并安装，且界面显著标注“未签名更新”；两者都没有（既无签名清单也无 SHA-256）则拒绝下载安装。
  `FREEHAND_UPDATE_FEED` 与 `$FREEHAND_HOME/update-feed.json` 本地覆盖只在开发模式（devMode）生效，打包版始终走 GitHub 最新 release；
  feed 的 `version` 必须与资产 URL 的 release tag 一致，低于或等于当前版本的更新被拒绝。清单/签名存在但验证失败仍拒绝安装；
  `FREEHAND_ALLOW_UNSIGNED_UPDATE=1` 仍用于本地安装器与非 Release URL。
  `tools/release.ps1` 在设置了 `FREEHAND_UPDATE_SIGN_KEY`（ed25519 私钥 PKCS#8 PEM）时签名并上传清单，私钥不入库；
  未设置时用 `-AllowUnsigned` 发布不带清单的版本。
- 该原生路径不新增 CLI 选项（避免改变与上游 `--help` 对照的选项集），只由环境变量启用。

## 7. 网络与外部请求（无遥测）

Freehand 不发送任何分析或用量遥测。除你配置的模型服务/网关与 MCP 服务器外，只有以下外部访问：

- **web/桌面页面的站点图标**：回复里的公网网页链接会请求 `https://www.google.com/s2/favicons`（`no-referrer`）；
  指向本机、私有网段、IP 字面量或主要代码托管站的主机**不会**出站（使用本地图标）。
- **模型目录同步**：只有你运行 `freehand models --sync`（或源码中的目录同步入口）时才读取
  `model_catalog_url`（默认 models.dev）；可设为空/null 关闭。
- **更新**：你执行 `freehand update` 且配置了 `FREEHAND_UPDATE_MANIFEST` 时才访问该地址；桌面壳只在你配置了
  更新 feed 时检查它。
- **GitHub Copilot**：使用 Copilot 时，由官方运行时按其自身凭据与条款与 GitHub 通信。

## 8. 已知边界与未实现项

- **没有沙箱**：处理不可信代码请使用容器/虚拟机（例如 `docs/` 中记录的容器用法）；提示注入是本类工具的固有限制。
- **自动安装与签名清单**：签名清单自 2026-12-23 起为可选——桌面端自动安装默认用 Release 资产 `sha256` 校验，无签名清单也可安装；本地安装器与非 Release URL 仍需显式 `FREEHAND_ALLOW_UNSIGNED_UPDATE=1`；`FREEHAND_UPDATE_MANIFEST` 路径无内建签名（见 §6）。
- TUI 的语法高亮是近似分词器（见 `docs/18` L-23）；Web 端 ChatGPT 浏览器登录与 CLI 共用同一 OAuth 流程（`crates/freehand-server/src/http/routes_settings.rs`，2026-12-18 已实现）。
  - **持久认证 MCP / ACP 私有 MCP** 上游仅 POSIX；本移植已提供跨平台 Rust 实现（见 README 已知边界）。
- Windows 的 bash 工具依赖 Git Bash；选择 shell 的顺序为 `FREEHAND_BASH` → Git for Windows 安装目录 → `PATH`
  （缺 Bash 时 Linux 回退 `sh`），与上游一致的搜索规则。

## 9. 安全检查清单（快速复核）

```powershell
. .\env.ps1
pwsh -File build.ps1 test --workspace --exclude freehand-desktop --no-fail-fast   # 含鉴权、路径、权限、进程树用例
pwsh -File build.ps1 test -p freehand-gates --test gates repository_static_checks_pass                                                 # 结构与静态检查
pwsh -File build.ps1 test -p freehand-gates --test gates acceptance_gate_passes                                   # 验收矩阵
pwsh -File build.ps1 test -p freehand-gates --test gates parity_guard_passes                                        # 差分语料与反作弊静态检查
```

说明：旧的 Python 工具已于 2026-12-18 归档到仓库外，以上门禁由 `cargo run -p freehand-gates --` 单一实现（`docs/18` L-87）。

相关文档：`docs/25-build-test-release.md`（环境与发布）、`docs/18-implementation-differences.md`（与上游的差异登记）、
`docs/audit/` 下的独立审计。

## 10. 可选产品化层（`freehand-rs`）

- `freehand-rs` 是随安装包附带的**统一运行时**（`crates/freehand-extras`）：核心 CLI 在进程内链接（`freehand-cli` 库），安装器只发 `freehand-rs.exe`（不再附带单独的 `freehand.exe`）；`freehand` 二进制仍由源码构建产出，供开发/测试/验收使用。核心命令面、协议、落盘格式与本仓库等价测试均不受影响；没有 `$FREEHAND_HOME/extras.json` 时参数由内嵌核心原样解析。核心子命令（`web`、`sessions`、`login` 等，包括 `--json sessions` 这类全局选项前置写法）不进路由池；`FREEHAND_SUBTASK_CHILD=1` 的子任务也不再次参与路由池，也不继承 failover 计划（连接设置以 CLI flags 传入）。
- **审批门**（`approval.enabled=true, mode="deny"`）：通过 `FREEHAND_BASH` 钩子把 bash 工具的每次 `-lc` 调用交给 `freehand-rs`，对内置规则（`rm -rf`、`mkfs`、`dd if=`、`git push --force`、`Remove-Item -Recurse`、`reg delete`、`shutdown` 等）与自定义 `extra_patterns` 命中时**拒绝执行**（退出 126，输出说明）；`--yolo`（或 `FREEHAND_EXTRAS_YOLO=1`、`mode:"yolo"/"off"`）对本次/配置放行。规则会在判定前归一化常见 shell 写法（`$'rm'`、`$IFS`/`${IFS}`、无空格重定向 `>/dev/sd`、`dd of=`、`del/rd` 组合开关），并递归解析解释器链（`cmd /c`、`powershell -enc/-Command`、`bash -c`、`eval`、`xargs`）；真实 shell 路径**不会**再导出给模型子进程（`FREEHAND_REAL_BASH` 不再设置），由门进程自行解析。Web `!command`、终端输入、workbench 终端 `start` 的 `command` 与 TUI `!command` 都经过同一个门（无交互终端时 `ask` 等同拒绝）。它**不提问**（bash 工具 stdin 为空）。这是“安全带”而非沙箱：规则不可能穷尽所有绕过，处理不可信代码请用容器/虚拟机。
- **路由池 + 请求级故障转移**（`routes[]`）：优先级 / 成功率降级（≥5 次且 <40%）/ 冷却 / 每日预算；`freehand-rs` 启动时设 `FREEHAND_EXTRAS_ROUTING` 让核心 `freehand-agent::failover` 按**每次模型请求**分类：401/402/403/404 与额度/认证码立即冷却并同一调用内换路由，429/5xx/连接交给 turn 重试且连续 2 次失败后冷却换路由，400/413/415/422 与上下文/内容码原样交回核心恢复分支（stream 层失败不换路）；每次尝试计日预算、状态只存 `extras-state.json`，不联网、不上报。只混用同一 transcript API 的路由，Copilot 不参与；显式 `--provider/--api-base/--api-key-env/--model` 时不用池；网络/路由失败可重放同一请求（在工具执行前的请求层），不会整任务重跑。子任务子进程带 `FREEHAND_SUBTASK_CHILD=1`，不再次 pick 路由池：它通过 CLI flags 携带父会话的连接设置，`FREEHAND_EXTRAS_ROUTING` 不传给子进程。
- **密钥**：`--setup` 通过既有 `freehand login <service> --key-env <NAME>` 保存到 `auth.json`（沿用 0600/ACL）；`extras.json` 只存**环境变量名**，不存密钥。
- **Python 边界**：Copilot 是唯一需要外部 Python 解释器的**可选** provider（`FREEHAND_COPILOT_PYTHON` 指向能 `import copilot, freehand.copilot_bridge` 的解释器，`uv tool install --python 3.12 "freehand-ai[copilot]"`）。不启用 Copilot 时，产品本身（安装包、CLI/TUI/Web/桌面、其余三个 provider）不需要 Python；仓库内不再有 Python 工具与假适配器，Copilot 的测试走真实适配器（`FREEHAND_COPILOT_PYTHON`；缺环境或未登录时 SKIP）。适配器默认自动发现本仓库的 **Rust 原生适配器 `freehand-copilot-bridge`**（stdio JSON-RPC 2.0 直连官方 Copilot CLI runtime，无需 Python；`FREEHAND_COPILOT_BIN` 可覆盖）；`FREEHAND_COPILOT_PYTHON` 仍可指向官方 Python SDK 适配器（`freehand-ai[copilot]`）。两者都要求本机有官方 Copilot CLI 运行时/凭据（`docs/18` L-87）。
- **审批门模式**：默认 `deny`（直接拒绝，不提问）；**桌面打包版首次启动**在数据目录没有 `extras.json` 时写入默认配置（`approval.enabled=true`、`mode:"deny"`），已有配置不覆盖；升级后数据目录仍无 `extras.json` 的旧用户首次启动也会补上默认配置。CLI 或从源码运行且没有 `extras.json` 时保持核心原有行为（不装门），可用 `--setup` 或手写 `extras.json` 启用。`mode:"ask"` 与 `deny` 一样会安装门，命中规则时在真实控制终端**完整显示整条命令**并提示 y/N（60 秒无应答/没有终端一律拒绝；过长无法完整显示的脚本直接拒绝，不截断展示）。`yolo` 或 `--yolo`/`FREEHAND_EXTRAS_YOLO=1` 放行本次；未知 mode 或启用门却找不到真实 shell 时启动失败（fail closed）。`mode:"ask"` 的放行只认一次明确 `y`，不记忆、不批量授权。`--force-with-lease` 的豁免只对“本次 git push 仅带 lease 选项、没有 `--force`/`-f`”成立；注释或另一条命令里出现该字符串不会关闭保护。`--setup` 新增的免费渠道预设只写 `extras.json` 的路由/日预算与 `auth.json` 的密钥（经 `freehand login`），不保存明文密钥到 extras。`--report` 只读本地 `extras-state.json` 与 `sessions/*/.state/meta.json` 聚合，不联网、不上报。

### 10.1 `--serve` 只读状态页与 `subtask` 并行子任务（2026-12-16）

- **`freehand-rs --serve [PORT]`**：只绑定 `127.0.0.1`（默认 8787）；只接受 GET/HEAD，其他方法 405；`Host` 必须是 `127.0.0.1:<port>` 或 `localhost:<port>`，否则 403（阻止 DNS rebinding 读页面）；响应带 `Cache-Control: no-store`、`X-Content-Type-Options: nosniff`、`Content-Security-Policy: default-src 'none'; style-src 'unsafe-inline'`、`Referrer-Policy: no-referrer`；HTML 所有动态字段做 HTML 转义；`/api/status` 只含路由名/provider/model/api_base/api_key_env 名/预算/计数/冷却/最近错误、审批模式、会话汇总，不读取 `auth.json`、不输出密钥值、prompt、transcript 或命令输出。该页面无写操作、无鉴权，只应在单用户本机使用（同机其他用户可按端口访问该只读信息）。
- **`subtask` 工具（`FREEHAND_SUBTASKS=1`，默认关闭）**：关闭时模型工具表与上游一致（仅 bash），调用名为 `subtask` 的未知工具仍返回 `unknown tool subtask`。开启后子代理运行 `freehand-rs -p <task> --json` 新进程（`FREEHAND_SUBTASK_CHILD=1`，不再次参与包装层路由池）：同 workdir、同 `FREEHAND_HOME`（新建独立会话目录）、继承审批门（`FREEHAND_BASH`）；连接设置以 CLI flags 传给子进程（不继承 `FREEHAND_EXTRAS_ROUTING` failover 计划），不会读取父会话 transcript。递归由 `FREEHAND_SUBTASK_DEPTH` 与 `FREEHAND_SUBTASK_MAX_DEPTH`（默认 2）限制，同一 turn 并发由信号量 `FREEHAND_SUBTASK_CONCURRENCY`（默认 4，上限 16）限制，单次超时默认 600s（`FREEHAND_SUBTASK_TIMEOUT_S` / `timeout_s` 1–3600）；超时或取消用 `taskkill /F /T`（Windows）/ 进程组 `kill(-pid)`（Unix，子进程 `process_group(0)`）终止整棵进程树。子进程输出只取最后一条 `result` 的 summary 作为工具结果交回父模型，错误/超时文本同样只是工具结果，不会使父 turn 崩溃。并发写同一工作区文件仍需模型自行分工；子任务不额外隔离文件系统或凭据（与 bash 工具同权限）。

### 10.2 SuperAgent 常驻层（2026-12-24，`docs/18` L-113～L-117）

- **形态与权限边界**：`freehand-rs superagent …` 是可选产品化层的独立子命令族（独立进程 + 独立 SQLite 状态目录 `$FREEHAND_SUPERAGENT_STATE_DIR`，默认 `~/.freehand-superagent`），只绑定回环面板；不塞进 `freehand web`（其 token 等于可执行命令的权限），也不新增/改动核心命令面、模型工具表或会话格式；Worker 是 `freehand-rs -p/--resume … --json` 子进程，仍受其 `FREEHAND_HOME` 中 `extras.json` 审批门约束。
- **凭据不落 SuperAgent 库**：`superagent.sqlite3`、日志、`status` 与面板 JSON 不存/不回显模型 key（模型凭据仍在 Worker home 的 `auth.json`，由既有 CLI/provider 读取；`doctor/status` 只报 `auth.json` 存在/可读）。GitHub 凭据在 `gh` 自己的隔离配置目录 `GH_CONFIG_DIR=<state>/gh`（`gh auth login` 写入，不写入 `superagent.json`/DB/日志）；`github.cli` 只存 `gh` 路径。Worker 子进程的 `FREEHAND_SUPERAGENT_*` 环境变量不含 token/密钥；提示词里的 `FREEHAND_SUPERAGENT_REPORT_FILE` 只是边车路径。

- **状态文件权限**：`web.json`（面板 bearer token，随机 32 字节 hex，每次 `run` 重新生成）、`gh/`、`reports/`、日志与状态目录使用 `freehand_core::fsutil::restrict_owner`（Unix 0600/0700、Windows `icacls` 收窄）；`superagent.json` 不含密钥。日志写盘前统一脱敏（`log::redact`：`token=`/`Bearer` 后的值、名称含 `KEY`/`SECRET`/`TOKEN` 且长度 ≥8 的环境变量值替换为 `[redacted]`）；`status` 展示 URL 时剥离 `?token=`，错误页/403 响应不回显 token。
- **无人值守审批门**：Worker 的 bash 调用仍经包装层安装的审批门钩子（shell 覆盖）进入既有审批门（规则见 §10）。`deny` 直接拒；`ask` 无控制终端时等价拒绝；`yolo`/`off` 或 `--yolo` 放行——只有操作者显式把 `executor.approval` 设为 `yolo` 才会出现，面板徽标与 `status` 显示 `approval: yolo`。`extras.json` **缺失＝门不安装**（`Approval.enabled` 默认 false）：`doctor` 报 error、`status` exit 3、`superagent run` 拒绝启动 Worker 并 exit 3（除非显式 `--allow-no-gate`，此时打印警告继续）；`extras.json` **损坏**＝fail closed（包装层启动 exit 2、门读失败 exit 126）。SuperAgent 不提供绕过门/沙箱的新开关，也不承诺系统级隔离：被策反的 Worker 能做一条以你的 OS 账户运行的 bash 能做的事（§1–§3）；需更强隔离请用专用 OS 账户/容器。

- **不可信输入与提示注入**：Issue/PR/评论/localfile 正文都是不可信输入。防线：allow list + 准入表（三格，默认未列出的均忽略）+ `acceptMode` 默认 `observe`（先在 `decisions`/面板看会接什么，再切 `auto`）；`inferred` 候选经模型研判，超时/失败在第三次记 `unavailable`（不猜）；Mandate 范围与规则 `instructions` 只是给 Worker 的指令文本、不是硬权限；Gate 是 `policy.rs` 的确定性纯函数；只看 liveness/健康/拒绝原因，不因提示内容改变授权。面板所有外部文本用 `textContent` 写入并截断（不渲染 HTML/Markdown，不拼 `innerHTML`）。不自动合并、不自动发布。
- **面板（独立回环服务）**：只绑 `127.0.0.1:<panel.port>`（无 `0.0.0.0` 选项）；四重校验顺序 Host（精确回环）→ Origin（若有须同源）→ 状态变更请求 `Content-Type: application/json` → `Authorization: Bearer <token>`（仅 `GET /` 可一次带 `?token=`，前端读后立刻存 `sessionStorage` 并用 `replaceState` 从地址栏移除，不写 `localStorage`）；拒绝统一 403 `text/plain` 且不读 body；所有响应带 CSP `default-src 'self'; frame-ancestors 'none'; base-uri 'none'`、`nosniff`、`no-store`、`no-referrer`；`panel.js`/`panel.css` 无内联脚本/样式、无外部资源；`PUT settings/<block>` 带 `revision` 乐观锁（不匹配 409），成功后原子写回 `superagent.json` 并应用 Policy 变更。面板 token 每次 `run` 随机生成、权限按 0600/ACL；`status`/面板 API 只展示 `api_key_env` 名与 `configured` 状态（不返回值），URL 展示前剥离 `?token=`。
- **已知边界**：面板控制面（Stop/Retry/Reevaluate/Pause/改 settings）属于高危凭据，不看板时应 `superagent stop-daemon`；Stop/Retry 会真实终止/启动 Worker 进程树；`status` 只读 DB/健康条目不写业务状态。§8.3 两个 M4 可选入口（Electron 菜单、`--serve` 摘要）与 M5 可选项（Webhook、PR 生命周期、自动合并、Web 前端标签页）本期未实现（设计 §10 默认）；实现与差异见 `docs/18` L-113～L-117。

- **参考调研与安全边界（2026-12-24）**：只读对照社区项目 `new-bot-main`（设计稿 §8.2.2）与官方原型 `dsh-superagent-prototype`（设计稿 §8.2.3），只借思路、不复制代码/依赖。官方原型的 `worker-bin` 命令 shim、`worker-gitconfig`、账号可推送 setup 检查、Feishu Source、按 Thread 的评估读取等均未在 v1 实现（P1/P2 待办，按设计稿 §10 裁量）；若后续实施，必须沿用本节的最小权限与凭据边界（不是沙箱、无自动合并、不把 token 写入 DB/日志/环境）。面板前端新增约定回归测试 `panel.rs::panel_frontend_keeps_its_security_and_polling_conventions`：断言页面仅一个外链脚本、无内联事件/样式，`panel.js` 不使用 `innerHTML/outerHTML/insertAdjacentHTML/document.write/eval(/new Function/localStorage/onclick=` 且保留 `textContent/sessionStorage/replaceState/confirm(/AbortController/visibilitychange/Authorization/setInterval/serverNow`，`panel.css` 无 `url(`。

- **2026-12-27 第二轮审查加固（`docs/18` L-123，R1–R9 / S-1–S-7）**：
  - **启动 Worker 前复核审批门（S-1）**：`superagent run` 只在入口检查一次 `extras.json` 的说法不再完整——现在每次 `run_worker` 启动 Worker 前（`executor.approval != "yolo"` 时）重新 `doctor::gate_info(&freehand_home)`；门缺失、损坏、禁用或为 `yolo` 即拒绝启动该 Worker（分配记 `failed_launch`、`health.gate=error`、error 日志），守护每个 tick 也复核并只在状态变化时写 health。`--yolo` 与 `executor.approval == "yolo"` 仍是显式放行。
  - **持久化 pid 先验身份再杀（S-3/R1）**：Worker 与守护的 pid 连同可执行名、创建时间写入数据库（`assignments.pid_started/pid_image`，schema v4）与 `web.json`（`pid_started/pid_image`）；`recover`/`stop_ticket`/stall watchdog/`stop_daemon`/`stop-daemon`/`restart` 在 `kill_tree` 前用 `process_id::verify_pid` 比对可执行名（`freehand-rs`/`freehand`）与创建时间，不匹配只记事件/health/日志并跳过 kill（照常清理状态行与 `web.json`）。同一守护自己刚 spawn、尚未回收的子进程句柄仍直接杀（pid 不可能被复用）。没有记录创建时间的旧行（schema v4 之前写入）一律不杀：`verify_pid(pid, None)` 恒为 `false`，只清理该行与 `web.json`（2026-12-27 复核补丁，`docs/18` L-123 ⑭）。
  - **状态目录全路径 owner-only（S-2）**：状态目录、`superagent.sqlite3`（含 `-wal`/`-shm`）、`log/` 与日志文件、`reports/`、`gh/` 在**创建时**就 `restrict_owner`（Unix 0700/0600；Windows `icacls` 收窄），不再依赖面板启用路径；`--once`、`panel.enabled=false` 同样生效。
  - **Worker 环境清洗（S-5）**：除路由池变量外，还从 Worker 环境剔除 `FREEHAND_EXTRAS_YOLO`、`FREEHAND_EXTRAS_ROUTE_FORCED`、`FREEHAND_BASH`、`FREEHAND_REAL_BASH`、`FREEHAND_ALLOW_UNSIGNED_UPDATE`，避免守护 shell 里的包装层开关静默放行 Worker 的审批门。
  - **脱敏按 token 前缀（S-6）**：日志与 `gh` 错误首行在 `token=`/`Bearer ` 与当前进程 env 密钥值之外，还按前缀脱敏 `github_pat_`、`ghp_`、`gho_`、`ghu_`、`ghs_`、`ghr_`、`sk-`（后接 ≥20 个 token 字符）。
  - **面板 token 的实际权限（S-4，据实说明）**：`PUT settings/executor` 与 `PUT settings/sources` 可写 `executor.prepare`（`bash -c` 执行）、`executor.root`（任意绝对路径）、`sources.github.cli`（任意可执行路径）——**持有面板 bearer token 等价于以当前用户身份执行任意命令**。面板 token 与 `freehand web` 的任意命令权限同级，不看板时应 `superagent stop-daemon`；面板只绑回环、token 仅存页面 `sessionStorage`、`web.json` 0600。
  - **面板静态资源不鉴权（S-7，据实说明）**：`GET /panel.js`、`/panel-pages.js`、`/panel.css` 与 404 只做 `Host`/`Origin` 校验，不要求 `Authorization: Bearer`（与 `freehand` 公共品牌资源同类处理）；它们不含秘密，`/`、`/api/*` 仍要求 token。
  - **产物与输入有界（R3/R6）**：prepare 输出尾部 1 MiB；Worker NDJSON 单行 1 MiB（超出截断丢弃）、stderr 尾部 2 KiB、每 Assignment 事件日志 16 MiB 后停写、sidecar 报告 256 KiB；localfile inbox 单文件 1 MiB（超限移 `processed/*.json.invalid`，不读入内存）、outbox 4 MiB 轮转 `.md.1`。
  - **任务文本走 stdin（R2）**：Worker 以 `-p - --json` 启动，任务文本经 stdin 传入，不再出现在 argv（不受 Windows 32,767 字符命令行上限）；会话 id 仅接受 `[A-Za-z0-9_-]{1,64}` 且不以 `-` 开头，`--resume=<id>` 单 token 传递（R7）。
  - **删除的顺序与门（R8，有意偏离上游）**：`Hub::remove` 只在目录**实际移入 `trash/` 之后**才 `emit({"type":"deleted"})`、`close()` 控制器并从注册表移除（上游是在移动前）；移动失败返回 500，控制器保持打开并放回注册表（`restore_delete`），会话仍可用——不会再出现“页面显示已删除、接口报 500”的矛盾。Windows 重试循环每次尝试单独取 `folder_gate` 写锁、重试睡眠期间释放（tombstone 仍全程有效），不再在 ~300 ms 重试期间阻塞其它会话的冷加载。`docs/18` L-123 ⑬。
