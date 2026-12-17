# X — 全仓库逐行审计与下一轮迭代需求（2026-12-16）

> 范围：`crates/*/src`（11 个 crate）、`desktop/src-tauri/src`、`crates/freehand-server/web` 前端、`xtask/` 与 `tools/` 门禁脚本。
> 方法：6 个独立子 agent 分块只读审计（逐文件通读 + 热点精读，要求 `file:line` 证据），主会话同时做自动扫描（`unwrap`/`expect`/`unsafe`/`allow(dead_code)`/`let _ =`/async 内同步 IO/CI 与文档漂移），并对 4 条高严重度结论做了源码复核。
> 原始 6 份报告归档于 [`X-raw-2026-12-16/`](X-raw-2026-12-16/)；本文件是汇总与迭代需求。
> 性质：**只读静态审计**，未编译、未跑测试、未启动 GUI/服务。

## 0. 摘要

- 覆盖面：Rust 生产代码约 98k 行（另有约 50k 行测试代码仅作对照）、web 前端约 15.7k 行、门禁脚本约 5.4k 行 Python + 4.1k 行 Rust（xtask）。
- 结论：工程质量基线高（注释逐条对上上游、测试密度高、路径/权限/错误信封多数有契约与测试），**无结构性架构问题**；但发现 **109 条问题：高 16 / 中 47 / 低 46**。
- 问题集中在五个主题：
  1. **落盘原子性与并发**：同一类"读-改-写/临时文件"存在 3–4 套实现，部分关键文件仍是非原子 `fs::write` 或没有锁（会话索引、快照索引、路由状态、桌面状态、设置、catalog、history、calltrace）。
  2. **子进程与取消生命周期**：`!command` 的 Stop 是空分支、输出无上限；ACP 的 `session/cancel` 永远读不到；取消 turn 不终止并发 `subtask`；`git ls-files` 不读 stdout 导致必然超时。
  3. **网络输入边界**：`Retry-After`/`stream_idle_timeout_ms` 可触发 `Duration::from_secs_f64` panic 或不可取消 sleep；模型发现 SSRF 守卫可被 IPv4-mapped IPv6 与 DNS 二次解析绕过；响应体/流式缓冲无上限；WS 握手无超时。
  4. **跨平台路径**：非 Windows 上 `path_text` 把 `/` 换成 `\`；Windows 上快照仓库键没有剥离 `\?\`；`pid_alive` 用子串包含判断；`user_home()` 优先 `HOME`。
  5. **门禁脚本盲区与漂移**：`parity_guard.py` 整目录跳过 `desktop/src-tauri/src`；两个测量脚本在 POSIX 上恒为 0；`tools/selfcheck.py` 与 `xtask/src/selfcheck.rs` 已漂移；CI 仍跑 Python 门禁。
- 另有 1 条**本轮之前未被发现的功能级缺口**：`anthropic_cache::cache_points` / `Relay` 从未接入生产路径（prompt-cache 断点只存在于文件与测试里），且与 `send.rs` 的 relay 是两份实现。
- 旧审计已登记、本轮复核仍存在：桌面壳 `csp: null`（T 报告 4.4）、自动更新未签名（V 报告）、前端 15.7k 行 JS 零单测（T 报告 4.7）。本轮新增的桌面壳问题是"重启换端口后导航/IPC 失联"与"更新在 UI 线程阻塞"。

## 1. 高严重度（16 条，按范围分组）

| # | 位置 | 问题与后果 |
|---|---|---|
| A1 | `crates/freehand-session/src/paths.rs:216-234` | `snapshot_store_under` 用 `canonicalize()` 结果直接 `hex16`。Windows 上 canonicalize 返回 `\?\C:\...`，未调用 `strip_verbatim_path` → 同一目录在 Rust 与 Python 侧落到**两个不同的快照仓库**（store 键分裂）。 |
| A2 | `crates/freehand-session/src/store.rs:612-629` | `create_at` 的 `create_dir_all` 对已存在目录成功返回，随后 `write_meta`（非原子 `fs::write`）直接截断重写 `session.json`；同秒 ID 碰撞时静默覆盖已有会话（Python 是 `mkdir(exist_ok=False)`）。 |
| A3 | `crates/freehand-session/src/transcript.rs:366-381` | `load_with_meta` 把"文件存在但 `read` 失败"降级为空/`last_good` 且清空 `transcript_sha`，下一次保存会覆盖仍然存在但暂时读不到的 `transcript.json` → 瞬时 I/O 错误变永久丢失。 |
| B1 | `crates/freehand-providers/src/retry.rs:106`；`transport.rs:558-564` | `Retry-After` 只做 `is_finite()`/`max(0.0)`，`Duration::from_secs_f64` 对 `1e300` 溢出 **panic**；对 `999999999` 变成不可取消的 31 年 sleep（默认 `max_retries: 4` 的 `post_json`/`post_stream` 路径可达）。 |
| C1 | `crates/freehand-cli/src/acp.rs:121-140`、`534-610` | `run()` 单线程读 stdin，`prompt()` 里 `block_on` 直到 `turn_end` 才返回 → prompt 运行期间的 `session/cancel` 永远读不到，编辑器"停止"无效。 |
| C2 | `crates/freehand-cli/src/acp.rs:556-561` | prompt 120 秒静默即放弃请求，但 turn 仍在后台跑；长 bash（最长 86400s）/subtask（默认 600s）会撞上。 |
| C3 | `crates/freehand-cli/src/usercommands.rs:253-259`、`skills.rs:219` | `path_text` 无条件 `.replace('/', "\\")` → 非 Windows 上 `/命令`、上下文块、信任键全部损坏。 |
| D1 | `crates/freehand-server/src/http/routes_terminal.rs:349-364` | `!command` 的 Stop 逻辑存在**空分支**：pid 登记前的早期 Stop 不终止进程；POSIX 只发 TERM 不杀进程组。 |
| D2 | `crates/freehand-server/src/http/routes_terminal.rs:332-345`、`376-386`、`397-409` | `!command` 的 stdout/stderr 无上限读入内存，末尾才截断。 |
| D3 | `crates/freehand-server/src/http/routes_settings.rs:1291-1321`、`1330-1385` | 模型发现 SSRF 守卫：IPv4-mapped IPv6 绕过；检查与实际连接之间二次 DNS 解析（TOCTOU）。 |
| E1 | `crates/freehand-tui/src/files.rs:128-176`（关键 `:153-168`） | `git ls-files` 不读 stdout 就等进程退出（`:169` 才 `stdout.take()`），大仓库必然 5 秒超时。 |
| E2 | `crates/freehand-workbench/src/snapshots.rs:199-205` | 检查点索引非原子 `fs::write`；解析失败静默返回空列表 → 下一次写入可能**静默丢失全部 `/undo` 历史**。 |
| E3 | `crates/freehand-workbench/src/workbench/mod.rs:867-902`；`snapshots.rs` `run_raw` | 子进程 stdout/stderr 无界缓冲（线程里 `read_to_end` 进 `Vec`）。 |
| F1 | `desktop/src-tauri/src/main.rs:207-220`、`328-334`、`343-364` | 服务由 watchdog 重启换随机端口后，`on_navigation` 闭包与 `SERVICE_PORT` 仍是旧端口 → 导航被拒绝、IPC 全部 refused，窗口永久失联。 |
| F2 | `desktop/src-tauri/src/menu.rs:451-497`；`main.rs:188-273` | 更新检查/安装同步跑在 UI 线程（`curl` 无超时、整文件 `read` 后做 SHA-256）；离线/慢网冻结窗口，安装器启动后 300ms 强制 `exit(0)`。 |
| F3 | `desktop/src-tauri/src/main.rs:326-342`、`275-297`、`378-403` | `desktop-state.json` 直接 `fs::write`（非原子）；`main.rs` 多个读改写路径未持 `STATE_LOCK`（只有 `menu::save_window` 持锁）→ 丢更新；文件内容为 `[]`/`null` 时 `Value` 下标写入 **panic**。 |

## 2. 中严重度（47 条，按主题归并；编号为 raw 报告内编号）

### 2.1 落盘原子性 / 并发 / 锁（12 条）
- **A6** 原子写三套实现：`store::atomic_write_json` 无目录 fsync、`write_meta` 完全非原子、`copilot::remember` 第三套（`store.rs:355-402`、`copilot.rs:284-311`）。
- **A7** `update_body` 对 `session.json` 读-改-写无锁，`title`/`preview` 互相覆盖（`store.rs:813-826`）。
- **A10** `fork_with` 中途失败留下孤儿会话目录；`copy_dir` 跟随符号链接（`store.rs:682-795`）。
- **B4** `extras-state.json` 非原子写且静默吞错，损坏后退回默认 → 冷却失效、日预算被绕过（`freehand-routing/src/config.rs:149-161`）。
- **B5** 路由计数器跨进程无锁，读改写竞争丢计数/丢冷却（`config.rs:653-661`、`router.rs:169-183`）。
- **B8** calltrace 落盘无 fsync、无跨进程锁；`rebuild` 直接 `fs::write` 覆盖（`calltrace.rs:540-612`、`688-699`）。
- **C7** 多处会话/状态文件（`config.json`、`prompt.md`、`acp-mcp.json`、`web.json` 等）用 `std::fs::write`，并发可读到半截 JSON（`live.rs:165-169` 等）。
- **D4** 设置文档读改写无锁且用固定名临时文件，并发/跨进程丢更新（`control/session.rs:50-59`、`215-257`）。
- **D6** 只读查看快照时非原子 `fs::write` 回滚 `snapshots.json`，与 `begin_under` 竞态（`routes_rewind.rs:417-430`）。
- **E8** 共享历史文件追加写无锁、多次 write、无界增长（`tui/history.rs:59-77`）。
- **E10** `catalog.rs::write_cache` 读改写合并无跨进程锁，并发 sync 丢更新（`catalog.rs:435-452`）。
- **F10** 向导先 `save_key` 再校验预算/写配置，失败后密钥已落盘、状态不一致（`extras/setup.rs:157-175`）。

### 2.2 子进程 / 资源上界 / 取消（8 条）
- **B3** 响应体与事件流无内存上限；流式路径整包二次拷贝再重新解析（`transport.rs:279`、`send.rs:1762-1806`、`1108-1154`）。
- **D5** `history()` 进程缓存无界增长，失效依赖 mtime+长度不可靠（`control/session.rs:714-745`）。
- **D9** `/api/models` 6 秒超时后阻塞任务仍在跑，重复请求堆积阻塞线程（`routes_settings.rs:1223-1237`、`1640-1651`）。
- **D10** PTY 终端表并发：上限可被突破；启动失败后终端滞留（`pty.rs:284-307`、`101-104`、`176-187`）。
- **E9** `move_path` 跨卷回退（copy+remove）非事务，失败留下目标副本并让重试被拒（`post.rs:384-393`）。
- **E12** bracketed paste 缓冲无上限；超长/畸形 CSI 丢弃缓冲区中其后正常输入（`terminal_input.rs:79-97`、`202-207`）。
- **C8** 取消 turn 时已启动的并发 `subtask` 不中止，子进程泄漏（`turn.rs:848-905`、`subtask`）。
- **F9** `--serve` 单线程串行 + 5 秒读超时，本地任意连接可饿死状态页（`extras/serve.rs:48-73`）。

### 2.3 网络 / 安全边界（6 条）
- **B2** `stream_idle_timeout_ms` 无上界，`1e300` 在生产请求路径 panic；`1e18` 等同无超时（`transport.rs:575-581`、`461`、`357`、`send.rs:547`、`copilot.rs:122`）。
- **B6** WebSocket 握手与代理 CONNECT 不在任何超时内（`ws.rs:648`、`577-636`、`487-491`）。
- **A4** 桌面端 `service_url_from_line` 用字符串前缀判 loopback，可被 `http://127.0.0.1:9@evil.com/?token=x` 绕过（`desktop-core/src/lib.rs:23-41`）。
- **A5** `feed_from_github_release` 无平台匹配资产时回退 `assets.first()`（常是源码 zip，`sha256` 为空）（`desktop-core/src/lib.rs:116-137`）。
- **E4** `export.rs::safe_url` 把协议相对 URL（`//host/path`）当相对引用放行，导出页可被引到 UNC/SMB（`export.rs:2033-2052`）。
- **F4** 审批门在 `extras.json` 损坏时 fail-open（`extras/gate.rs:183`），与主进程 fail-closed 矛盾。
- **F11** 审批规则按小写子串：漏报 `rm -r --force`/`rm --recursive --force`/多空格/`format d:`，误报 `git push --force-with-lease`（`gate.rs:20-61`）。

### 2.4 跨平台 / 校验 / 协议一致性（10 条）
- **A8** `version_newer` 把预发布后缀当 0：`0.1.6-rc.1` 解析为 `0.1.0`（`desktop-core/src/lib.rs:68-80`）。
- **A9** `settings.rs` 未移植上游 `compaction` 校验，坏配置被读入并写回（`session/src/settings.rs:81-114`）。
- **B7** `anthropic_cache::cache_points`/`Relay` 生产路径从未调用；`send.rs` 有第二份 relay（`anthropic_cache.rs:44`、`187-254`；`send.rs:1120-1170`）。**功能级未接线**。
- **B9** `reqwest::Client` 仅在默认超时时复用；自定义超时每次请求重建客户端，builder 失败静默丢弃超时（`transport.rs:597-621`）。
- **C4** TUI `!shell` 从不重置取消令牌：Esc 取消过 turn 后下一条 `!命令` 被立刻杀掉（`live.rs:1579-1670`）。
- **C5** Windows `pid_alive` 用子串包含判断，几乎必然误判（`cli/web.rs:583-590`）。
- **C6** OAuth 回调 `percent_decode` 对非 ASCII 百分号转义按字节切片 **panic**（`cli/oauth.rs:148-170`）。
- **C9** `turn.rs::bump` 丢失浮点/饱和处理，与 `agent.rs::bump` 不一致（`turn.rs:2615-2620` vs `agent.rs:1105-1109`）。
- **E6/E7** 选区宽度两套实现（手写表 vs `unicode_width`）CJK/emoji 错位；`commands.rs::fit` 按字符数截断（`selection.rs:124-156`、`commands.rs:2023-2033`）。
- **E11** `input_anchor` 在光标移动/历史回溯/提交后未清理 → 陈旧选区（`tui/app.rs:1668-1699`、`934-941`）。

### 2.5 运行时 / 阻塞 / 静默降级（5 条）
- **D7** 搜索/文件列表把阻塞任务失败（含 panic）静默降级成 200 空结果（`routes_search.rs:461-467`、`691-695`）。
- **D8** 多个 async handler 直接在运行时线程做同步文件/子进程 IO（`routes_actions.rs:90`、`148`、`routes_workbench.rs`、`routes_misc.rs`、`routes_search.rs` 等）。
- **F2**（已列高）之外：`F9`/`F8`——`--doctor` 的"核心程序存在"判断恒真（`report.rs:87`）；退出码 `as u8` 截断使 Windows 大退出码变"成功"（`main.rs:366`、`gate.rs:211`）。
- **F12** `drag-report.json` 写到编译期源码目录，生产构建也在写（`desktop/src-tauri/src/drag.rs:265-298`）。
- **E5** `copy_tree` 符号链接回退为"跟随链接递归"，链接环可无限递归（`post.rs:1070-1099`）。

### 2.6 门禁脚本（4 条）
- **F5** `tools/parity_guard.py:112` 的目录判断把整个 `desktop/src-tauri/src` 跳过（反作弊门禁对桌面壳形同虚设）。
- **F6** `tools/contract_extract.py:104`、`tools/measure_byte_assertions.py:48` 写死 Windows 反斜杠 → POSIX 上恒统计 0。
- **F13** `tools/selfcheck.py` 与 `xtask/src/selfcheck.rs` 已漂移（Python 版 `check_state_paths` 误报 `.state`、`production_prefix` 未排除测试；非 strict 永远退出 0）。
- **F15**（低，但属门禁）`xtask/src/selfcheck.rs:346-358` `production_prefix` 按字节切分可能落在 UTF-8 字符中间 panic（本轮实现引入，应修）。

## 3. 低严重度（46 条）与测试盲区

低严重度集中在四类，逐条见 raw 报告（每条均带 `file:line`）：吞错/静默降级（`let _ =`、写文件错误、解析失败回退默认）、TOCTOU/临时文件可预测、文案与缩进边界、以及"两处实现漂移"。较值得顺手处理的：
- `session::transcript.rs:195-202` `link_over` 失败残留 `.tmp`；`:511-513` `py_round_1` 对 NaN/Inf 静默写 `null`；
- `core/src/lock.rs:64` 等 `Instant + Duration` 溢出 panic（用 `checked_add`）；`core/src/tools.rs:155-166` `is_numeric` 宽于 Python `isdigit`；
- `session::paths`/`store` 缺碰撞与 verbatim 对照测试；`server` 的 `log_target` 只识别明文 `token=`/`ticket=`（`server.rs:441-460`），`excerpt` 用 `to_lowercase()` 后下标切原串（`routes_search.rs:537-549`）；
- `providers` 的 `BodyError::is_retryable` 固定 `retry_after=None` 与 `StreamFailure::is_retryable` 结论相反（`transport.rs:129-137`）；取消 `ModelError` 三处形状不一（`send.rs:504-506`/`616`/`ws.rs:167-168`）；本地地址判定 `starts_with("127.")`（`transport.rs:630-639`）；
- `tui/clipboard.rs:435-437` Unix 下 `which` 不看可执行位；`workbench::get::skills` 单个坏 `SKILL.md` 让整表 500（`get.rs:923`）；`limits::user_home` Windows 优先 `HOME`（`limits.rs:100-108`）；
- `extras/notify.rs:208-218` 去重表清空后重复通知；`extras/main.rs:91-98` `--route` 吞下一参数；`tools/release.ps1:99-108` token 进 curl 命令行。
- **测试盲区**：并发/竞态、进程组终止、DNS/SSRF 边界、缓存失效、UTF-8 边界（`production_prefix`）、非 Windows 路径、以及上述每条修复对应的反例测试普遍缺失。

## 4. 与现有文档的关系（本轮新发现或已过期）

- `docs/25-build-test-release.md:402` 仍写 cargo-deny"尚未接入 CI"，但 `.github/workflows/ci.yml:56` 已有 `EmbarkStudios/cargo-deny-action@v2` —— 文档过期。
- CI 的 `gates` job（`.github/workflows/ci.yml:39-49`）仍用 `setup-python` 跑 `tools/selfcheck.py`/`acceptance.py`/`parity_guard.py`；`cargo xtask check`/`acceptance` 已可替代前两者，但尚未切换。且 `tools/selfcheck.py` 与 `xtask/src/selfcheck.rs` 已开始漂移（raw: extras-desktop-gates F13）。
- `docs/28` §9"尚未实施"仍列 §1.2 transcript 增量日志、§1.3 会话索引、§1.4 前端构建、§2 归档、§3 产品缺口；本轮不重复立项，但其中"§3 Web 端 ChatGPT 登录"等仍有效。
- 上一轮 T 报告 4.4（桌面 `csp: null`）与 4.7（前端零单测）、V 报告"自动更新未签名"仍成立；本轮新增的 F1/F2/F3 是桌面壳更高优先级的可用性/稳定性问题。
- 本轮新发现的功能缺口：`anthropic_cache` 打点链路未接线（B7）、`settings.rs` 的 compaction 校验缺失（A9）、`--doctor` 恒真（F8）、`parity_guard` 跳过桌面壳（F5）。

## 5. 本轮迭代需求（R1–R8）

> 每条需求都可由 `cargo test --workspace --exclude freehand-desktop`、`pwsh -File build.ps1 test`、`cargo xtask check`、`cargo xtask acceptance --strict` 验收；新增测试名建议带对应发现编号（如 `x_a2_create_at_collision_does_not_overwrite`）。

### R1（P0）落盘原子性与读写一致性收口
- **范围**：A2、A3、A6、A7、A10、B4、B5、B8、C7、D4、D6、E2、E8、E10、F3、F10 及低项中的残留 `.tmp`。
- **做法**：把 `freehand_core::fsutil::{write_atomic, write_atomic_unique}` 定为唯一原子写入口（含目录 fsync 与 Windows 重试），替换 `store::atomic_write_json`/`write_meta`/`copilot::remember`/`snapshots` 索引/`extras-state.json`/设置/`catalog`/`history`/桌面状态等；所有读-改-写持锁（会话锁或专用 lock）；读取错误区分 `NotFound` 与其它 I/O 错误（后者上抛，不得清空 sha/允许覆盖）；损坏 JSON 先备份为 `.corrupt` 再回退默认；`create_at` 用 `create_dir` + 有界重试；`fork_with` 失败清理目录，`copy_dir` 不跟随符号链接。
- **验收**：并发 `set_title`/`set_preview`、并发 `sync`、并发 `store` history 不丢更新；`create_at` 预建同名目录返回 `AlreadyExists`；不可读 transcript 不被 last_good/空覆盖；`[]`/半截 JSON 不 panic 且保留备份；`grep -rn "fs::write(" crates/*/src` 仅剩白名单并带注释。

### R2（P0）取消语义与子进程生命周期
- **范围**：C1、C2、C4、C8、D1、D2、D5、D9、D10、E1、E3、E9、E12。
- **做法**：ACP `run()` 把 stdin 读取移入独立线程/任务，prompt 期间并发处理 `session/cancel`；删除 120s 静默失败（改心跳或无限等 `turn_end`）；`!command` 补全早期 Stop 分支，POSIX 按进程组发信号（Windows 保持 taskkill/JOB）；取消 turn 时 abort 所有 `subtask` 并杀子进程树；TUI `!shell` 开始时重置取消令牌；`git ls-files` 边读 stdout 边等退出；所有子进程输出改为有界头尾缓冲（如 1 MiB）；PTY `start` 单次持锁检查并失败回滚；bracketed paste 设上限。
- **验收**：ACP 两条集成测试（sleep 中 `session/cancel` 3 秒内 `stopReason=cancelled` 且子进程退出；>120s 无事件仍 `end_turn`）；Esc 后 `!echo hi` 正常 `[exit 0]`；取消含 2 个 subtask 的 turn 后子进程 2 秒内退出；大仓库 `git ls-files` 不超时；输出 10 MB 的命令内存有界。

### R3（P0）网络与输入边界
- **范围**：B1、B2、B3、B6、B9、D3、C5、C6、F 报告 F4/F8/F9（审批门 fail-closed、doctor、退出码截断）。
- **做法**：`Retry-After` 统一 clamp 到明确上限（如 300s）并用 `Duration::try_from_secs_f64`；`stream_idle_timeout_ms` 增加 0.001..=3600s 校验；响应体/流式累计字节设上限（默认 64 MiB，可配）并去掉原始 `all` 二次拷贝；WS TCP 连接、代理 CONNECT、TLS 握手全部套 `timeout(response_timeout)`；按超时值缓存 `reqwest::Client`；模型发现 SSRF 守卫拒绝 IPv4-mapped IPv6/6to4/Teredo，解析一次后直接连该 IP（禁止二次解析），解析失败 fail-closed；`gate::run` 配置读取失败拒执行；`--doctor` 用真实 PATH 查找；退出码不能表示时映射为非 0。
- **验收**：`Retry-After: 1e300/1e20/999999999` 不 panic 且有界；`stream_idle_timeout_ms: "1e300"` 不 panic；超 64 MiB 响应返回明确 `ModelError`；`discovery_ip_allowed`/`discovery_address_allowed` ≥8 条负例（含 `::ffff:127.0.0.1`）；`http://127.0.0.1:1@evil.com/?token=x` 被拒；`gate` 配置损坏测试拒绝执行。

### R4（P1）桌面壳：端口生命周期、更新与状态文件
- **范围**：F1、F2、F3、A4、A5、A8、A13、A14，以及 drag-report/notify/copy_tree 低项。
- **做法**：服务端口放入可变的共享状态（`AtomicU16` 或 `Mutex<Option<u16>>`），`on_navigation` 与 `trusted_caller` 读同一来源；watchdog/恢复重启成功后先更新端口再 `navigate`，失败写日志并弹出恢复对话框。更新检查/安装改 async + `spawn_blocking`，`curl` 加连接/总超时，SHA-256 流式；安装器启动失败不退出并清理临时文件。`update_state(f)` 统一所有 `desktop-state.json` 读写（同锁、非对象/损坏备份、tmp+rename）。`service_url_from_line` 用 `url::Url` 严格校验 scheme/host/port/token；无平台资产时 `feed_from_github_release` 返回 `None` 且要求 `sha256` 非空；`version_newer` 拒绝非数字/带后缀标签；`installer_path_allowed` 收紧到 `$FREEHAND_HOME/updates/`；`drag-report.json` 仅 debug/`FREEHAND_ALLOW_REPORT` 且写到 service home。
- **验收**：`freehand-desktop-core` 新增单测覆盖 userinfo 绕过、`?xtoken=`、预发布版本、无平台资产、安装器路径；桌面壳状态并发/损坏/`[]` 单测；`cargo test -p freehand-desktop` 通过；手工清单：杀掉服务由 watchdog 重启后页面按钮仍可用。

### R5（P1）跨平台路径与契约对齐
- **范围**：A1、A9、C3、C5、E17、F17（timeout_is_seconds）及低项中的路径/权限。
- **做法**：`path_text` 仅在 Windows 改写并合并 `usercommands/skills/headless` 三份实现；`snapshot_store_under` 先 `strip_verbatim_path` 再算 key；`pid_alive` 用 Win32 `OpenProcess`/`GetExitCodeProcess` 或按 PID 列精确匹配；`user_home` Windows 优先 `USERPROFILE`；在 `read_settings_under` 补 `compaction` 形状校验并复用 `SettingsError`；`timeout_is_seconds` 对齐 Python `isdigit`。
- **验收**：非 Windows `path_text("/tmp/a") == "/tmp/a"`；快照 key 与 Python fixture 一致且同目录不同拼写同 key；`pid_alive(未占用 pid)` 为 false 且不被其它 pid 的数字子串误判；坏 `compaction` 被拒绝且 `config.json` 不被覆盖。

### R6（P1）门禁单一来源与脚本修复
- **范围**：F5、F6、F13、F15、F16、F17，以及 CI/文档漂移。
- **做法**：CI `gates` job 改为 `cargo xtask check` + `cargo xtask acceptance --strict`（仅 parity 相关 job 保留 Python）；`tools/selfcheck.py`/`acceptance.py` 标记为对照件或删除，避免双维护；修 `parity_guard.py` 桌面目录判断并断言扫描文件数（含 4 个 desktop 源文件）；`contract_extract.py`/`measure_byte_assertions.py` 改 `path.parts` 且零结果退出 1；修 `xtask/src/selfcheck.rs::production_prefix` 的 UTF-8 边界（按 `floor_char_boundary` 或 `char_indices`）；`cargo-deny` 文档与 CI 对齐；`tools/release.ps1` token 不再进命令行；`rust_build.py` 清理规则收紧。
- **验收**：`cargo xtask check`、`cargo xtask acceptance --strict`（69/0/47/3）通过；CI 两个 job 通过；`parity_guard` 备注中出现 desktop 文件且计数 ≥4；POSIX 上两个统计脚本非空且 `rows.is_empty()` 时退出 1；`production_prefix("中文#[cfg(test)] mod tests")` 不 panic。

### R7（P2）TUI / Workbench 交互与持久化正确性
- **范围**：E4、E5、E6、E7、E8、E10、E11、E12、E13-E19、C4、A10。
- **做法**：统一宽度/截断到 `unicode_width`（`selection`、`commands::fit` 复用 `log::cell_width`/`layout::fit`）；`input_anchor` 在历史/移动/提交/`set_input` 时清理；`safe_url` 拒绝 `/` 开头与含反斜杠/控制字符的 URL；`copy_tree` 用 `symlink_metadata`，遇链接环报错；`move_path` 失败回滚或返回明确可重试错误；`merge_text` 改用不可预测的独占临时目录；`skills` 单文件失败跳过并带 warning；`write_private` 走原子写 + Unix 0600；`snapshots` 目录链接在 Windows 用 `remove_dir`。
- **验收**：emoji ZWJ/VS16/CJK 宽度选区单测；`safe_url("//evil/share") == None`；链接环不递归；并发 history store 不交错；`skills` 坏文件不 500。

### R8（P2）未接线项、文档与长期项
- **范围**：B7、A9、`docs/28` §9 剩余项、`docs/25` 漂移、`docs/07` 台账。
- **做法**：决定 `anthropic_cache` 接线或登记"未接线"并合并 relay；把本轮修复按提交同步到 `docs/07-reconciliation.md`、`docs/28` §9 进度段、`docs/25` 门禁说明；把 `docs/28` §1.2 transcript 增量写、§1.3 会话索引、§2 vendor/parity 清理继续保留为下一阶段候选，不与本轮混做。
- **验收**：文档无与代码相反的陈述（至少覆盖 cargo-deny、门禁命令、测试数）；`docs/audit/X-raw-2026-12-16/` 作为证据索引。

## 6. 建议执行顺序

1. **批次 1（约 1–2 天，先止血）**：R1 + R2 + R3 中高项（数据丢失、取消失效、SSRF/panic/无界内存）。每项带反例测试后再改下一项。
2. **批次 2（约 2–4 天）**：R4（桌面壳）+ R5（跨平台）+ R6（门禁单一来源，CI 切 xtask）。
3. **批次 3（约 3–5 天）**：R7（TUI/Workbench）+ R8（未接线/文档）+ 测试盲区补齐（并发/进程组/DNS/UTF-8/非 Windows）。

## 7. 本次审计的覆盖与局限

- 6 个子 agent 各自列出了未逐行读完的文件（见每份 raw 报告的"未能覆盖/存疑"）：core 的 `copilot.rs` 并发循环、`py.rs`/`jsonpy.rs` 部分函数；providers 的 `anthropic_cache` 接线面；server 的 web `md.js` XSS 边界；tui/workbench 的 `mcp.rs`/`export.rs` 仅定向抽查；extras 未实机验证 Windows 特有行为。
- 全部结论来自静态阅读；本轮未运行 `cargo test`、未启动 GUI/服务。4 条高严重度结论已回读源码确认（A1、A3、B1、C3）。
- 109 条中"低"级 46 条只做了归类摘要，完整条目请看 `X-raw-2026-12-16/` 下 6 份原始报告。

---

原始报告索引：`X-raw-2026-12-16/core-session-desktop-core.md`、`providers-routing.md`、`agent-cli.md`、`server-web.md`、`tui-workbench.md`、`extras-desktop-gates.md`。

---

## 8. 修复状态（2026-12-16 同日落地）

全量修复实现已开始并覆盖**全部 16 条高严重度**与大部分中严重度；所有改动经 `cargo xtask check`、`cargo xtask acceptance --strict`（69/0/47/3）与 workspace 测试验证。

### 已修复（高 16/16）
- **A1** `snapshot_store_under` 先 `strip_verbatim_path` 再算 key；新增 `x_a1_*` 测试。
- **A2** `create_at` 用 `create_dir` + 拒绝重名；`write_meta` 走 `fsutil::write_atomic`；新增 `x_a2_*` 测试（既有 fixture 测试每例独立 sessions 根）。
- **A3** `load_with_meta` 区分 `NotFound` 与其他 I/O 错误（`TranscriptStore::read_failed`），`save_transcript` 拒绝覆盖；新增 `x_a3_*` 两个测试（含 `link_over` tmp 清理）。
- **A6/A7/A10** 原子写统一到 `fsutil::write_atomic(_unique)`；`update_body` 持 Session 锁；`fork_with` 失败清理目录、`copy_dir` 拒绝符号链接。
- **B1** `Retry-After` clamp 至 `MAX_RETRY_AFTER_SECS = 300`，`retry_in` 用 `try_from_secs_f64`；**B2** `response_timeout` clamp 0.001..=3600 且非有限值回默认；**B3** 响应体/流式上限 `MAX_BODY_BYTES = 64 MiB`；**B6** WebSocket 握手/代理 CONNECT/TLS 统一套 `request.stall` 超时；**B9** `reqwest::Client` 按超时缓存（32 项上限）；新增 `x_audit_fixes.rs`（Retry-After、stream_idle_timeout）。
- **C1/C2** ACP stdin 移到独立线程 + 无界通道，prompt 循环 `select!` 处理 `session/cancel`，去掉 120s 静默失败；**C3** 三处 `path_text` 仅 Windows 改分隔符并剥 verbatim；**C5** `pid_alive` 解析 tasklist CSV 的 PID 列；**C6** `percent_decode` 改字节级解码（不再切片 panic）。
- **D1/D2** `!command` 空 Stop 分支补全、Unix 用 `process_group(0)` + `kill_tree` 杀整树，输出改 `Captured` 头尾有界（1 MiB）；**D3** SSRF 守卫拒绝 IPv4-mapped IPv6/6to4/Teredo，解析一次并 `resolve()` 钉住 IP（无法解析仍交请求报 network，保持既有测试）。
- **E1** `git ls-files` 边跑边读 stdout（线程 drain）；**E2** snapshots 索引原子写 + 损坏备份 `.corrupt`；**E3** `workbench::run`/`snapshots::run_raw` 输出 8 MiB 有界。
- **F1** `SERVICE_PORT` 热更新并让 `on_navigation`/`trusted_caller` 读实时值，watchdog/恢复 `navigate_to_service` 先更新端口；**F2** `check_updates` 改 async/`spawn_blocking`，菜单检查与安装放到线程，curl 加连接/总超时，SHA-256 流式（`sha256_file_hex`），安装器立即失败检测；**F3** `STATE_LOCK` 统一（menu 与 IPC 共用 `update_state`），原子写 + 非对象/损坏备份。

### 已修复（中，摘要）
- **A4/A5/A8/A13/A14** 桌面核心：`service_url_from_line` `Url::parse` 严格校验；无平台资产/无 sha256 返回 `None`；`version_newer` 拒绝非数字段；release URL 逐段解码校验；安装器限定 temp 或 `home/updates`（测试同步更新）。
- **A9** `read_settings_under` 增加 compaction 形状校验（对象、布尔、非负整数/null）。
- **B4/B5** 路由状态：`try_save_state` 原子写、损坏备份、`mutate_state` 跨进程锁；failover/extras 改用 `mutate_state`。
- **B10/B11/B12** 错误体有界读取并保留读错说明；本地地址按 `Ipv4Addr::is_loopback/is_unspecified`；`BodyError::Failure` 用 `StreamFailure::is_retryable`。
- **C4** TUI `!shell` 启动前 `control.reset()`；**C7** live/headless/acp 的 config/prompt/task/mcp 状态写改原子写（acp-mcp 另加 `restrict`）；**C8** `SubtaskGuard` 提前返回时 abort 子任务；**C9** `turn::bump` 兼容整值浮点并饱和。
- **C12** `decode_base64` 校验长度/填充；**C15** live shell 输出 2 MiB 上限。
- **D4** 设置读改写持 `config.lock` 且原子写；**D5** `history()` 缓存 32 项上限；**D6** 快照索引回滚原子写；**D7** 搜索/文件列表 worker 失败返回 500；**D10** PTY `start` 单锁完成上限检查+插入，命令写入失败回滚。
- **E4** `safe_url` 拒绝 `//` 与反斜杠；**E5** `copy_tree` 对目录符号链接报错而非跟随；**E6/E7** 选区宽度改用 `log::cell_width`、`commands::fit` 改用 `layout::fit`；**E8** history 单次写 + 锁 + 256 KiB 上限；**E9** `move_path` 失败回滚目标；**E10** `write_cache` 跨进程锁（锁文件在 temp，home 仍只有 models.json）；**E11** submit/历史回溯清 `input_anchor`；**E12** bracketed paste 10 MiB 上限，畸形 CSI 只消费当前序列。
- **F4** 审批门 `extras.json` 读取失败拒绝执行（126）；**F5** `parity_guard.py` 修 `desktop/src-tauri/src` 目录判断；**F6** 两个测量脚本改 `path.parts` 且空结果退出 1；**F7** 退出码 8 位映射不再把 256 变 0；**F8** `--doctor` 真查 PATH；**F11** 规则加多空格归一、`rm -r --force` 等与 `--force-with-lease` 豁免；**F12** `drag-report` 仅 debug 或 `FREEHAND_ALLOW_REPORT`；**F13** `tools/selfcheck.py` 的 state-path 豁免与 xtask 对齐；**F15** `production_prefix` 按 UTF-8 边界切分。
- **A15/A16/A17** `timeout_is_seconds` 排除全角分数等非 `isdigit` 字符；`py_round_1` 非有限值写 0.0；锁 deadline 用 `checked_add`（十年封顶）。

### 仍未实施（留待下一批）
- **B7** `anthropic_cache` 打点接线（需要改 Anthropic 请求构造与 trace 签名）；**B8** calltrace fsync/跨进程锁与 `rebuild` 原子写；**B13–B18** 低项。
- **D8** async handler 内剩余同步 IO（`routes_actions` 的 `hub.remove`/`configure`、`routes_misc` 设置、`routes_search` 若干读）；**D9** `/api/models` 超时后阻塞任务单飞；**D11–D19** 低项（含 SSE 安全头、日志脱敏、`g_pdf` 先读后判等）。
- **E13–E19** 低项（clipboard 可执行位、`merge_text` 临时目录、skills 单文件失败、`limits::user_home`、`write_private`、snapshots 符号链接等）。
- **F9** `--serve` 并发/缓存；**F10** 向导事务顺序与 EOF；**F14** 通知去重；**F16/F17/F18/F19** 低项（rust_build 清理、release.ps1 token、参数边角、重复代码）。

### 回归
- 新增测试：`crates/freehand-session/tests/session_store.rs`（A1/A2/A3/link_over）、`crates/freehand-providers/tests/x_audit_fixes.rs`（B1/B2）、`freehand-desktop-core` 内新增负例；README 测试函数数更新为 1856。
- 全量 `pwsh -File build.ps1 test --workspace --exclude freehand-desktop --no-fail-fast`：123 个测试目标通过（本轮首跑仅 2 个既有断言因新契约更新后通过）。

### 第二批（同日晚续）
- **B8** calltrace：`Trace::new` 持 `calltrace.lock` 跨进程锁；`append` 写后 `sync_data`；`rebuild` 的 blobs/requests 改原子写。
- **B7** 记为已知缺口并写入 `anthropic_cache.rs` 模块文档（未接线，等待请求构造改造）。
- **D8（部分）** `p_delete`/`p_config`/`g_archived`/`g_commands`/`g_session_models` 的阻塞 IO 移入 `blocking::run`；`p_mcp`/`p_suggestion` 等剩余点仍待迁移。
- **D9** `models_now` 按 home 维护进程内 `try_lock` 单飞（并行测试/多 home 互不干扰），忙时读该 home 的缓存或内置列表，不再无限堆积阻塞线程。
- **F9** `--serve` 每连接线程 + 32 并发上限 + 2s 读超时；**F10** `ask` 遇 EOF 中止、全部输入校验通过后才 `save_key` 与写 config。
- **F14** 通知去重表满时逐出单个而非整体清空；**F16** `rust_build.py` 清理限定在自身 TEMP 根内；**F17** `release.ps1` token 改从临时 header 文件传给 curl；**F18** `--route` 不吃选项、`--serve 12abc` 报错。
- **E13** Unix 剪贴板助手检查可执行位；**E14** `merge_text` 独占创建不可预测临时目录；**E15** `skills` 跳过坏文件；**E16** `files.cut` 只在真正截断时置真；**E17** `user_home` Windows 优先 `USERPROFILE`；**E18** `write_private` 改原子写 + 0600；**E19** 目录符号链接用 `remove_dir`。
- **A12** `copilot::remember` 走 `fsutil::write_atomic_unique`；**C13** `update` staging 写后 `sync_all`；**F13** `parity_guard` 仅在 `#[cfg(test)] mod tests` 处截断生产代码。
- **仍留待第三批（低优先/较大改动）**：B13–B18（取消错误形状、jitter 熵、config clone、重复代码等）；D8 其余 handler；D11–D19（html_preview 端口 0 返回、SSE 安全头、日志脱敏、excerpt 大小写、g_pdf 先读后判、kept_pictures、pty read 重建等）；C10/C11/C14（headless 吞写错、sessions export 路径、权限遗漏）；F19 重复代码。

### 第三批（同日晚）
- **B13** `ModelError::cancelled()` 单一构造（499 / code `cancelled` / "the turn was cancelled"），send/ws/copilot 路径统一；**B14** 路由计日注释明确为 UTC；**B15** `convert::push_tool_call` 去掉两个 `expect`；**B16** jitter 改 splitmix64 混合（时钟 + 计数器 + pid）。
- **D8（补全）** `p_suggestion`、`p_mcp` 的 `read_settings`/`save_mcp_servers` 移入 `blocking::run`。
- **D11** `HtmlPreviews::url` 返回 `Result`（监听/线程启动失败成 500 而不再给 port 0）；**D12** SSE 响应补 `nosniff`/`no-referrer`；**D13** `log_target` 键 percent-decode + 大小写无关脱敏；**D14** `excerpt` 用小写→原串字符映射；**D15** `g_pdf` 先 `metadata` 判 30MB 再读；**D16** `kept_pictures` 应用 `image_max`；**D17** `pty::read` skip=0 时直接克隆；**D18** `host_is_own` 文档明确仅两种小写回环写法。
- **C10** headless 写 prompt/config 失败打印 stderr 告警；**C11** `sessions export` 只读取解析后位于会话目录内的 `output` 路径；**C14** `mcp` 持久守护进程状态文件改原子写 + `restrict`；**B18** 删除重复的 `body_streamed` 计算。
- **仍为已知低优先（未改）**：B17（每次调用 clone config 的性能项）、B18 的 Anthropic 坏帧上报、D17 的增量读缓存、D19/F19 重复实现合并。

### 第四批（收尾：原“仍为已知低优先”的四项）
- **B17** `SendConfig::api_key_env` 只构造 `key_env` 需要的两个键（`api_key_env`/`api_base`），不再为每次调用克隆整份 config。
- **B18（剩余）** 增量 Anthropic 回调遇不可解析帧时记录 `ModelError`（带 SSE event 名与数据），并在组装回复前上抛，不再被静默跳过。
- **D17（剩余）** `pty::read` 增加 `(char skip, byte offset)` 上次读缓存，滚动回退时自动失效/平移，轮询只走新增字符。
- **D19/F19** 去重：server 的 `open_store` 合并为 `routes_extras::open_store`（rewind 复用）；desktop 的 `copy_home_tree`/`copy_tree` 合并为 `copy_tree(from, to, skip_ephemeral)`；xtask 的 `walk`/`read_text`/`sha256_hex` 提取到 `xtask/src/util.rs`。

至此审计报告 §1–§3 的 109 条（高 16 / 中 47 / 低 46）全部有对应修复或明确文档登记。
