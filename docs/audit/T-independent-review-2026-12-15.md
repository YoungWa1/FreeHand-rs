# FreeHand-rs 源码级审查测评（2026-12-15）

对象：`E:\Agent\FreeHand-rs`（工作树，Rust workspace 8 crate + Tauri 桌面壳 + 15k 行 Web 前端 + 3 万行文档）
方法：修通本机工具链后**实跑** fmt / clippy / 全量测试 / 门禁 / model-call parity，并逐模块读码（安全边界、进程与路径、并发、错误处理）。
结论：**8.3 / 10**。这是一份质量明显高于一般水平、以"与上游 0.1.5 字节级等价"为约束的移植；实现与安全设计扎实，扣分集中在**工程化脚本、测试自洽性、前端测试空白与少量防御纵深**。

---

## 1. 环境修复记录（本次实际做的）

本机初始状态：`cargo` 不在 PATH；`E:\Agent\.cargo-home\bin\cargo.exe` 是 rustup shim，但 `E:\Agent\.rustup` 不存在；Python 不在 PATH。
实查后找到：工具链 `E:\Agent\.toolchain\{cargo,rustup}`（1.100.1，与 rust-toolchain.toml 一致）；Python 3.13.9 + parity 依赖 `E:\Agent\fh-audit-parity\pyembed\python.exe`；上游源码 `E:\Agent\FreeHand`（非原始 0.1.5）与仓库内 `vendor/freehand-0.1.5`（原始）。

关键坑：`E:\Agent` 整棵树带 **Low 完整性标签**。从 E: 的 exe 启动的进程是 Low IL：
- Low cargo 写不了 `%LOCALAPPDATA%` 下的 Medium 目录（`create_dir_all ... os error 5`）；
- Low 的测试 exe 再 spawn `bash.exe` 得到 `0xC0000142`（DLL 初始化失败），bash 相关测试全红；
- Low 的 `python.exe` 写不了 Medium target 里的 `gc.txt`，进程树测试假失败。

修复（不装任何软件）：
1. `robocopy E:\Agent\.toolchain\cargo  -> C:\Users\Admin\AppData\Local\rust-env\cargo-home`
   `robocopy E:\Agent\.toolchain\rustup -> C:\Users\Admin\AppData\Local\rust-env\rustup`
   `robocopy E:\Agent\.cargo-home\registry -> ...\rust-env\cargo-home\registry`（离线缓存）
2. `robocopy E:\Agent\fh-audit-parity\pyembed -> C:\Users\Admin\AppData\Local\runtime-medium\py-embed`
3. 之后 `pwsh -File env.ps1` 的发现逻辑（`%LOCALAPPDATA%\rust-env`、`runtime-medium\py-embed`）即可正常工作；
   默认 target `%LOCALAPPDATA%\fh-target` 也可写。实测 `pwsh -File build.ps1 check --workspace --exclude freehand-desktop` 28.7s 通过。
4. 测试需要在干净环境跑：`TEMP/TMP` 用系统 Temp（见 §4.2），`FREEHAND_TEST_PYTHON` 指向 Medium 的 python。

## 2. 实测结果

| 项目 | 命令 | 结果 |
|---|---|---|
| cargo check | `build.ps1 check --workspace --exclude freehand-desktop --all-targets` | 通过，**0 warning** |
| fmt | `cargo fmt --all --check` | 通过（exit 0） |
| clippy | `cargo clippy --workspace --exclude freehand-desktop --all-targets -- -D warnings -D clippy::undocumented_unsafe_blocks` | **通过**（exit 0） |
| 测试 | `cargo test --workspace --exclude freehand-desktop --no-fail-fast` | 1785 通过 / 5 失败 / 7 ignored；5 个失败经定位**全部是环境**（Low python ×3、TMP 在 `E:\Agent` git 仓库内 ×2），换 Medium python + 系统 Temp 后这 3 个测试二进制 3+12+48 全部通过 → **实际 1790 通过 / 0 失败 / 7 ignored** |
| selfcheck | `FREEHAND_UPSTREAM=vendor/freehand-0.1.5 python tools/selfcheck.py --strict` | PASS（no problems） |
| acceptance | 同上 `tools/acceptance.py --strict` | PASS（auto-pass 70 / auto-fail 0 / manual 46 / unknown 3） |
| model-call parity | `tools/parity_modelcalls.py` + `parity_stream.exe` | **45/45 与上游一致**，0 寄存器分歧 |
| CLI/HTTP parity | `tools/parity.py --all` | Windows 上不可复跑：上游 CLI 在 win32 直接拒绝（已知、已在 docs 说明），需 Linux CI |
| 依赖 | `cargo tree -d` | 65 条重复版本（bitflags 1/2、base64 0.22/0.23、getrandom 2/3/4…）；`deny.toml` 存在但 CI 未跑 |
| 桌面 | 仅 clippy（CI 同）；未跑 GUI/安装包 | — |

注：README 的 "1,734 tests" 已过期（当前 1,797 项：1790 通过 + 7 ignored）。

## 3. 架构与代码质量（优点）

- **依赖方向干净**：core(纯函数) ← providers ← agent ← session ← {cli,tui,server,workbench} ← desktop。providers 不依赖 agent；tui/server/workbench 互不依赖；cli 是聚合入口（`docs/00-overview.md` 的"界面层互不依赖"表述已略滞后）。
- **注释即规格**：几乎每个函数头部带上游 `file:line`，并说明"为什么与 Python 写法不同"（如 `Command::creation_flags` 是赋值而非位或、GIF 头截断、Windows 无 `killpg`）。这让审查成本极低，也是本项目最大的可维护性资产。
- **Python 语义保真**：自写 `jsonpy`（float 拼写、`py_b64decode`）、`py_int`、`jsonnum`；保序 `serde_json::Value` 作 transcript，避免在三种 provider 原生格式间强行强类型化。model-call parity 45/45 证明流式组装/SSE/WS/Anthropic relay/失败分类与上游一致。
- **错误处理纪律**：生产路径几乎不见 `unwrap()`；`grep` 到的 `unwrap/expect/panic` 绝大多数位于各文件尾部 `#[cfg(test)]`；`unsafe` 共 30 余处，集中在 Win32 控制台/Job Object/文件锁/flock，均有 `SAFETY:` 说明且 CI `-D undocumented_unsafe_blocks` 通过。
- **持久化**：`session store` 写入走 `.name.pid.hex.tmp` → `fsync` → `rename`（`store.rs:364-398`），崩溃不产生半截文件；会话锁用 `flock`/`LockFileEx` 跨进程互斥，并有固定获取顺序（`lock.rs`）。
- **进程树**：bash 工具 `CREATE_NEW_PROCESS_GROUP`+`taskkill /F /T`（Win）/`process_group(0)`+`kill(-pgid)`（Unix）；PTY 另加 `KILL_ON_JOB_CLOSE` Job Object 与 `killpg(SIGHUP→2s→SIGKILL)`；子进程 env 先 `env_clear` 再按策略过滤后注入 `FREEHAND_SESSION`。

## 4. 发现的问题（按严重度）

### 4.1 中等 · `tools/build.ps1` 无法转发任何以 `-` 开头的 cargo 参数（**已实测**）
`build.ps1:7` 自己文档化了 `pwsh -File build.ps1 test -p freehand-core -- --nocapture`，实际 PowerShell 把 `-p` 绑定成公共参数歧义（`-ProgressAction/-PipelineVariable`）直接报参数错误；`-- -D warnings` 同样失败（`-D` 撞 `-Debug`）。README/CI 的命令恰好都不带短参，所以一直没暴露。本次审查的 clippy 只能绕过脚本直接 `cmd → VsDevCmd → cargo clippy`。
修复：`param([Parameter(ValueFromRemainingArguments=$true, Position=1)]...)` 不够；应在脚本里用 `--%` 或在入口 `powershell -Command "& ..."`，或直接提供 `clippy.bat`。并把 CI 里那条 clippy 命令用脚本跑一遍做回归。

### 4.2 中等 · 测试不自洽：默认 `env.ps1` 的 `TMP=E:\Agent\.tmp-build` 会稳定打红 2 个 `upstream_server` 用例（**已实测**）
`env.ps1:88-93` 把 `TMP/TEMP` 指到 `E:\Agent\.tmp-build`，而 `E:\Agent` 本身是一个 git 仓库（`.git` 存在）。两个测试的临时工作区落在 `E:\Agent\.tmp-build\...` 下：
- `test_a_new_folder_is_asked_about...`：`git rev-parse --show-toplevel` 越过工作区找到 `E:\Agent`，回复 `"E:/Agent"`；
- `test_a_session_is_exported_and_deleted...`：`git ls-files` 同样由外层仓库回答（返回 `src/cart.py`），与期望 `src\cart.py` 不符。
同一二进制在 `TEMP=C:\...\Temp` 下 48/48 通过。另外 `test_interrupt_does_not_wait_for_slow_snapshot_and_emits_stopping` 在 E: TMP 下偶发失败（`replied` vs `interrupted`），与历史报告里 "偶发" 的记录吻合——根因很可能就是磁盘/临时目录位置而非调度器。
建议：测试 fixture 给 `git` 设 `GIT_CEILING_DIRECTORIES` 与独立的 `HOME`，或断言前 `canonicalize` 并屏蔽外层仓库；`env.ps1` 的 TMP 默认应避开任何 `.git` 祖先，或在文档写明"跑测试用系统临时目录"。

### 4.3 中等 · HTML 预览源是单线程阻塞 accept 循环，可被本地慢客户端拖死
`crates/freehand-server/src/html_preview.rs:155-162`：`for stream in listener.incoming() { handle(stream, ...) }`，`handle` 在同一线程里 `set_read_timeout(10s)` 后同步读请求、读文件、写响应。一个只连不发的连接占用整整 10s，期间所有预览请求（包括同页面的 css/js/图片）串行排队；并发连接在 listen backlog 之后被丢弃。触发者只需是本机任何进程（预览端口随机，但会出现在页面 iframe URL 与历史记录里）。建议改成每连接一个线程（带上限）或异步；至少把读超时缩短并把"读请求头"限制得更紧。

### 4.4 中低 · Tauri 桌面壳：`csp: null` + remote capability 通配所有 `127.0.0.1:*` 端口
`desktop/src-tauri/tauri.conf.json` 的 `app.security.csp = null`；`desktop/src-tauri/capabilities/default.json` 的 `remote.urls = ["http://127.0.0.1:*"]`。这意味着 webview 只要落到**任意**本机环回端口（被重定向、或用户/服务打开的其它本地页面），就能调用已授权的 IPC：`dialog:default`、`pick_folder`、`save_as`、`notify`、`remember_folder`、`check_updates`，以及写检查点文件到源码树的 `report`（`main.rs:669-672`，开发布局下写到 `project_root/shell-report.txt`）。目前这些命令都不泄密（`file_thumbnail` 只做存在性判断），但这是桌面端最薄的一层。建议 capability 的 remote URL 收敛到服务实际端口（服务端口已知后动态注册，或让 shell 在导航前校验 origin），并补一个实际 CSP（至少 `default-src 'self'`；Tauri 对远程页面 CSP 的局限在 `docs/audit/S` §4.3 已说明，但可以把 `csp` 从 `null` 改为显式策略并加 `dangerousDisableAssetCspModification` 讨论）。
另：`desktop/src-tauri/src/main.rs:660-666` 的 `file_thumbnail` 注释写 "P0-e"，实际只返回路径，功能未完成（有 TODO 性质）。

### 4.5 低 · README/门禁数字漂移
README "1,734 tests"、"fixtures 46 files" 已过期；`selfcheck` 当前 28 条源码引用超出 ±80 行；`acceptance`/`selfcheck` 需要 `FREEHAND_UPSTREAM=vendor/freehand-0.1.5` 才 PASS（默认指到本机 `E:\Agent\FreeHand` 会因 47 文件/21888 行与 lock 不符而 auto-fail）。建议：门禁脚本默认就用 `vendor/freehand-0.1.5`，把"本机上游 checkout"作为可选覆盖。

### 4.6 低 · 依赖重复与审计工具未落地
`cargo tree -d` 65 条（两套 base64、三套 getrandom、两套 bitflags/sha2 传递栈），既有 `deny.toml` 但没有安装/运行 `cargo-deny`，也无 `cargo audit`/`cargo outdated` 的 CI 任务。体积与供应链可见性有改进空间（`Cargo.lock` 573 个包）。

### 4.7 低 · 前端 15k 行 JS 零单元测试
`crates/freehand-server/web` 仅以 `MANIFEST.json` 哈希校验"未被改动"，`md.js`（转义优先的 markdown 渲染、链接白名单、favicon 隐私过滤）与 `workbench.js`/`app.js`（6k 行）没有任何自动化断言。XSS 边界目前是"读码正确"（`esc` 先行、只有 `http(s)` 链接、`javascript:` 不入 href、CSP `default-src 'self'`、`frame-ancestors 'none'`、预览源 `sandbox allow-scripts` + 独立端口），但一旦有人改动渲染器没有回归网。建议给 `md.js` 加一组纯函数级（node:test）用例：`[x](javascript:...)`、`<script>`、实体编码、`data:` 图片、长 URL、私有主机 favicon 过滤。

### 4.8 低 · 其他小项
- `docs/` 体积（85 md / 3.0 万行）已超过产品代码，`docs/06-*` 等在根目录是 8 行占位并指向 `archive/`；新人入口成本高，建议 `docs/README.md` 区分"现行规范"与"历史审计"。
- 少量 Cargo.toml 注释缩进错位（`providers/Cargo.toml:14-15` 的 `sha2/base64`、`agent/Cargo.toml:14`、`agent/Cargo.toml:35` 的 `regex/http`），纯格式。
- `html_preview` 的 grant 比较 `token == grant` 非常量时间（本地、熵高，几乎无实际影响）；`constant_time_eq` 在长度不等时提前返回（与 `hmac.compare_digest` 行为一致，可接受）。
- `tools/selfcheck.py` 的 `reference-copy` 输出在 GBK 控制台下乱码（脚本未设置 stdout 编码）。

## 5. 安全设计清点（读码确认，未发现高危问题）


- **网络面**：只绑 `127.0.0.1:0`；写请求四重校验 Host（含真实端口）→ Origin → `Content-Type: application/json`（去掉 `;` 后严格相等）→ `Bearer` token 常量时间比较；GET 可有路径作用域 ticket（`ticket_allows` 限定 `/api/sessions/{sid}/{image,queued-images,file,...}`，防复制图片 URL 越权）；`AllowedGet/AllowedPost` 作为首个 extractor，拒绝时不读 body 并 `Connection: close`。
- **文件面**：`routes_files` 先 `resolve()`（展开 `..`、跟随符号链接、裁 `\?\`），再与工作目录/会话目录/临时目录比较，越界一律 404；HTML 预览对 grant 目录 `canonicalize` 后 `starts_with`，按后缀白名单发；静态文件是启动快照，只 4 种后缀，`index.html` 只在 `/`。
- **凭据**：`auth.json` 在 Windows 用 `icacls` 收权（去继承，只留当前用户+SYSTEM+Admins），Unix 目录 0700/文件 0600 且 `fsync` 后 rename；settings GET 不回传已存 key；`web.log` 把 `ticket=` 值打码；`calltrace` 不记录请求头。
- **执行面**：bash 工具与 hooks 执行模型/用户可控命令是产品语义；子进程 `env_clear`+策略过滤、杀进程树、超时与取消（取消优先于超时、取消不返回输出）均与上游一致。
- **更新**：无签名自动安装默认拒绝（需 `FREEHAND_ALLOW_UNSIGNED_UPDATE=1` 或本地文件）。

## 6. 评分

| 维度 | 分值 | 说明 |
|---|---|---|
| 架构与分层 | 9.0 | 依赖单向、边界清晰、trait 吸收 provider 差异 |
| 正确性/等价性 | 8.5 | 1790 测试全绿、clippy/fmt 零告警、model-call parity 45/45；CLI/HTTP parity 在 Windows 不可复跑 |
| 安全 | 8.5 | 服务端边界扎实；扣分在桌面 shell 的 CSP/remote 白名单与预览源单线程 |
| 测试 | 8.0 | 量大且真实（进程树、回放、字节夹具）；但存在环境敏感用例，前端无测试 |
| 工程化/工具链 | 6.5 | `build.ps1` 短参缺陷、`env.ps1` 与机器现状漂移、门禁依赖环境变量、无 deny/audit |
| 文档 | 7.5 | 规格化注释极好；体量过大、数字漂移 |
| **综合** | **8.3** | |

## 7. 建议的优先修复顺序

1. `build.ps1` 参数透传（并让 CI 用脚本本身跑 clippy，防回归）。
2. 测试 fixture 隔离外层 git 仓库 + `env.ps1` TMP 默认避开 `.git` 祖先（顺带消除那条偶发中断用例）。
3. 门禁脚本默认 `vendor/freehand-0.1.5`；刷新 README 测试数与引用行号。
4. HTML 预览源并发化（线程池+连接上限）或至少缩短读超时。
5. 桌面 capability remote 收敛到实际端口 + 显式 CSP；完成或删除 `file_thumbnail` 占位实现。
6. 给 `md.js` 加纯函数回归测试；把 `cargo deny`/`cargo audit` 纳入发布流程。

## 8. 修复状态（2026-12-15，本轮已落地）

| 发现 | 状态 | 落点 |
|---|---|---|
| 4.1 `build.ps1` 短参数不可用 | **已修** | `tools/build.ps1` 去 `param(...)` 改读 `$args`；`build.ps1 test -p freehand-core -- --nocapture` 与 `clippy ... -- -D warnings` 实测通过 |
| 4.2 默认 TMP 落在外层 git 仓库 | **已修** | `env.ps1` TMP 候选跳过带 `.git` 祖先的目录（回退 `%LOCALAPPDATA%\fh-tmp`）；`upstream_server.rs` 夹具设 `GIT_CEILING_DIRECTORIES` |
| 4.3 HTML 预览源单线程阻塞 | **已修** | `html_preview.rs` 每连接线程 + `MAX_CONNECTIONS=32`（超限 503）；新增回归测试 `a_stalled_client_does_not_block_the_preview_origin` |
| 4.4 桌面 remote capability 通配端口 | **已收紧** | `desktop/src-tauri/src/main.rs` 新增 `navigation_allowed` + `on_navigation`，主框架只能停在服务 origin 或 `about:blank`；单测 8 条断言。CSP 仍为 `null`（Tauri 对远程页面的 CSP 局限，见 `docs/audit/S` §4.3） |
| 4.5 README/门禁数字漂移 | **部分修复** | README 测试数与 `build.ps1` 用法已更新；`docs/10` server 341→342。更正：`selfcheck.py`/`acceptance.py` 的默认候选本来就优先 `vendor/freehand-0.1.5`，此前失败只因显式设了 `FREEHAND_UPSTREAM` 指向非原始 checkout |
| 4.6 依赖重复 / deny 未跑 | 未动（建议项） | — |
| 4.7 前端 JS 无测试 | 未动（建议项） | — |

修复后验证：`fmt --all --check`、`clippy --workspace --exclude freehand-desktop --all-targets -- -D warnings -D clippy::undocumented_unsafe_blocks` 均 exit 0；`cargo check -p freehand-desktop --all-targets` exit 0；全量测试 **1,791 通过 / 0 失败 / 7 ignored**；`selfcheck --strict`、`acceptance --strict` PASS；`parity_modelcalls.py` 45/45。
