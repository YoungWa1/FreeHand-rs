# 审计报告：server+web

## 结论

本次只读审计覆盖 `crates/freehand-server/src`（约 16.5k 行 Rust）与 `crates/freehand-server/web`（约 18k 行 JS/CSS/HTML），重点通读了 HTTP 层（auth/body/reply/static/server）、hub、sse、html_preview、routes_*（files/session/settings/search/misc/terminal/actions/rewind/workbench/extras）、control（mod/session/actions/suggest/turn 关键路径）、pty，以及 web 的 auth/state/timeline/md/app 关键路径。整体工程质量较高：路径穿越与符号链接、CSRF 边界、凭据脱敏、错误信封大多有明确契约与对应测试。

但仍发现 3 个高严重度缺陷：`!command` 的停止逻辑存在空分支、命令输出的内存无上限累积、以及模型发现 SSRF 守卫可被 IPv4-mapped IPv6 与 DNS 二次解析绕过。另有若干并发/原子写、阻塞 IO 误用运行时线程、错误被吞与资源无界增长问题，以及多处重复实现。

测试面上，各路由的契约测试很密，但**并发/竞态、进程组终止、DNS 相关安全边界、缓存失效**几乎无覆盖，是本轮最需要补的盲区。

## 发现（按严重度排序）

### F1 [高] `!command` 的 Stop 逻辑是空分支，早期 Stop 无法终止进程；POSIX 下只发 TERM 不杀进程组
- 位置：crates/freehand-server/src/http/routes_terminal.rs:349-364、crates/freehand-server/src/http/routes_terminal.rs:234-287
- 现状：`run_shell_for` 的等待循环里写着
  ```rust
  if sid.is_some_and(|sid| {
      shell_stopped().lock()...contains(sid)
  }) {}
  ```
  注释说“act on it here, under the same lock”，但分支体为空，没有任何 `kill`/`terminate`。`stop_shell` 在 pid 尚未登记时只置 `shell_stopped` 标记并返回 `true`，该标记此后只用于在结束时给输出追加 `[stopped]`（:385-393），进程继续跑到底。另外 POSIX 分支（:280-285）只对直接 pid 发 `SIGTERM`，不向进程组发信号，也不在超时后 `SIGKILL`；与 pty.rs:1-33 明确实现的 `killpg(SIGHUP)→SIGKILL` 契约不一致。
- 问题/后果：`interrupt` 竞态窗口内的 `!command`（如长构建）变成不可停止、且 `ShellGuard` 未释放前该会话无法再发 `!command`；POSIX 下子进程（`bash -lc "sleep 999"` 的子进程）在直接 pid 被杀后仍存活，成为孤儿进程。
- 建议：在等待循环的空分支里实际执行 `child.kill()`（或对登记的进程组发信号）；POSIX 下改为 `setsid` + `killpg`（TERM，2s 后 KILL），Windows 保留 `taskkill /T /F` 并在 `try_lock` 成功时 `kill()`；补一个“pid 登记前 Stop”的单测。

### F2 [高] `!command` 的标准输出/错误被无上限读入内存，末尾才截断
- 位置：crates/freehand-server/src/http/routes_terminal.rs:332-345、routes_terminal.rs:376-386、routes_terminal.rs:397-409
- 现状：`collect()` 把管道读到的每个 64KB 块无条件 `extend_from_slice` 到 `Arc<Mutex<Vec<u8>>>`；只有进程退出后才 `truncate_middle(&text, 40_000, None)`（:386）。`child.stdout`/`stderr` 两条线程同时写入同一个 `Vec<u8>`。
- 问题/后果：任何一次 `!command`（模型可触发的工具回显或用户输入）输出几百 MB/GB 就会把整个输出留在内存，直到命令结束；这是可被普通命令直接触发的无界增长与 OOM 面。同时没有整体运行时长上限。
- 建议：在 `collect` 阶段就只保留头部与尾部各 ~N 字节（例如 64KB + 64KB 环形缓冲），中间的字节只计数；对齐 Python 端 `truncate_middle` 的语义但把上限前移；加一条“输出 100MB 的命令只在内存保留 ≤128KB”的测试。

### F3 [高] 模型发现 SSRF 守卫：IPv4-mapped IPv6 绕过 + 检查与请求之间二次 DNS 解析（TOCTOU）
- 位置：crates/freehand-server/src/http/routes_settings.rs:1291-1321、routes_settings.rs:1330-1385
- 现状：`discovery_ip_allowed` 对 `Ipv6Addr` 只判 `fe80::/10`、`fd00:ec2::254`、unspecified、multicast；`::ffff:169.254.169.254`（IPv4-mapped）的 `segments[0]==0`，全部条件都为 false，因此**被放行**。同时 `discovery_address_allowed` 用 `to_socket_addrs()` 自行解析一次（:1297），随后 `reqwest` 在发送时再解析一次，两次结果不必相同（DNS rebinding / 低 TTL 轮换）；解析失败直接 `return true`（:1297-1300）。该请求会带上 `auth.json` 里保存的 API key。
- 问题/后果：`config.json` 里把 `api_base` 指向解析为 link-local/metadata 地址的主机（或 `::ffff:169.254.169.254` 字面量）即可让本机进程携带已存凭据访问云元数据/内网端点，绕过本函数的设计目标（注释明确说这是为了阻止“带凭据访问云元数据”）。
- 建议：对 IPv6 额外拒绝 `to_ipv4_mapped()`/`to_ipv4()` 后再走 IPv4 判定（并拒绝 deprecated 的 6to4/Teredo 段）；解析失败改为拒绝（fail-closed）；用 `ClientBuilder::resolve()` 或自建 resolver 把校验过的地址钉死给 reqwest（或直接以已解析 IP 建连并设 `Host`/SNI），消除二次解析窗口；补 `::ffff:169.254.169.254`、`[::ffff:a9fe:a9fe]`、`0.0.0.0`、`fd00:ec2::254` 的拒绝单测。

### F4 [中] 设置文档的读改写没有锁且使用固定名临时文件，并发/跨进程会丢更新或损坏
- 位置：crates/freehand-server/src/control/session.rs:50-59、session.rs:215-257；调用方 http/routes_settings.rs:215-225、http/routes_session.rs:211、http/routes_misc.rs:180、http/routes_workbench.rs:154
- 现状：`write_json` 用 `path.with_extension("tmp")` 这一**固定名**临时文件，然后 `rename`；`save_setting` = `read_settings` → 改一个键 → `write_settings`，全程无互斥，也不像 `auth.json` 那样用 `write_atomic_unique` + fsync。多处路由（`/api/settings`、`/api/projects`、`/api/mcp`、workbench 的 `list_project`）以及 CLI 都会读写同一个 `$FREEHAND_HOME/config.json`。
- 问题/后果：(1) 两个并发 POST（例如改 `web_theme` 同时加项目）都基于旧快照写回，一个键的修改静默丢失；(2) 两个写入者共用 `.tmp` 文件名，后写者覆盖前者的临时文件，可能 rename 到半写内容或 `ENOENT`；(3) `rename` 前不 `sync_all`，断电后可能得到 0 字节或截断的 `config.json`（`auth.json` 路径已改用 `fsutil::write_atomic_unique`，这里没有）。
- 建议：统一用带唯一名 + fsync 的原子写（复用 `freehand_core::fsutil::write_atomic_unique`）；把 `save_setting`/`write_settings` 做成持有 `config.lock`（`freehand_session::lock` 已存在）的 RMW，或由 `Hub` 持一把进程内 `Mutex` 串行化所有设置写入；补并发写测试。

### F5 [中] `history()` 的进程级缓存无界增长，且失效依赖 mtime+长度不可靠
- 位置：crates/freehand-server/src/control/session.rs:714-745
- 现状：`static CACHE: OnceLock<Mutex<HashMap<PathBuf, (len, mtime, images_mtime, Value)>>>` 以目录为键，只插入不淘汰，值是整份 history 的 `Value` 克隆。失效条件为 journal 的 `(len, mtime_nanos)` 与 `images/` 目录 mtime。
- 问题/后果：守护进程长期运行时，每打开过一个会话就永久保留其完整 history（长会话可达数 MB），内存只增不减；`mtime` 更新若与旧值同秒/文件系统粒度粗、或同长度改写（rewind 覆盖写而非追加）会命中陈旧缓存，页面看到旧历史。`images/` 内新增/删除文件在部分文件系统不会更新父目录 mtime 的精度上也可能漏检。
- 建议：改为有上限的 LRU（例如 32 个会话/总字节上限），并在失效键里加入 journal 内容哈希的前若干字节或 inode；给 `history` 的缓存失效加测试（同长度改写、新增图片、删除图片）。

### F6 [中] 只读查看快照时用非原子 `fs::write` 回滚 `snapshots.json`，且与 `begin_under` 存在竞态
- 位置：crates/freehand-server/src/http/routes_rewind.rs:417-430、crates/freehand-server/src/http/routes_extras.rs:461-473
- 现状：两处 `open_store` 完全相同：先读 `snapshots.json` 原始字节，调用 `snapshots::begin_under`（会写入一条新 checkpoint 到 git 与 index），再把旧字节 `std::fs::write` 回去（或 `remove_file`）；错误一律 `let _ =` 忽略。`routes_extras` 里 `g_changes`/`g_rewind_preview` 与 `routes_rewind` 的 `p_undo`/`p_rewind` 都可能并发调用，工作台还有跨进程的 CLI。
- 问题/后果：窗口期内 index 的临时状态对并发读者可见；回滚是直接截断写，崩溃会留下半截 JSON，之后所有快照视图报错；`let _ =` 让“回滚失败”完全静默。两处重复实现也意味着修复容易只改一半。
- 建议：让 `freehand_workbench::snapshots` 暴露只读打开（不记录 checkpoint）的构造器，彻底去掉“写了再回滚”；做不到时至少用 `atomic_write_json` 且把失败上抛；合并两份 `open_store` 到 `control` 或 `routes_extras` 导出。

### F7 [中] 搜索/文件列表把阻塞任务的失败（含 panic）静默降级成 200 空结果
- 位置：crates/freehand-server/src/http/routes_search.rs:461-467、routes_search.rs:691-695
- 现状：`g_search` 用 `.await.unwrap_or_else(|_| (Vec::new(), Vec::new()))`，`g_files` 用 `.await.unwrap_or_default()`。而 `http/blocking.rs` 的文档契约明确说 worker panic/取消要变成统一的 500 信封，而不是静默降级。
- 问题/后果：`git`/磁盘/解析期间的 panic 或取消被吞成“没有搜索结果/没有文件”，用户和日志都看不到故障（而 `record_activity` 只记状态码 200）。与同 crate 其他路由的错误处理不一致。
- 建议：两者都改用 `blocking::run(...)?`（或 `.map_err(|e| e.into_response())`），让 worker 失败呈现 500；补一条“注入 panic 得到固定 500”的测试。

### F8 [中] 多个 async handler 直接在运行时线程做同步文件/子进程 IO
- 位置：crates/freehand-server/src/http/routes_actions.rs:90（`hub.remove`：加锁、trash、git）、routes_actions.rs:148（`controller.configure` 写 config.json）、 http/routes_misc.rs:77、180（`read_settings`/`save_setting`）、 http/routes_search.rs:84（`listed_sessions` 遍历目录）、routes_search.rs:114、261（`commands_for`、`read_config`）、routes_search.rs:114 与 routes_actions.rs:57-63（`controller.suggest` → `history()` 重建）
- 现状：这些路径在本 crate 有统一约定——凡文件 IO 一律 `blocking::run`/`io`（见 `http/blocking.rs` 与各路由的大量注释）。上列处直接同步调用。
- 问题/后果：在 `#[tokio::main]` 多线程运行时上，一次慢操作（大量会话的 `listed_sessions`、`trash_under`、`root` 上的 git）会占住一个 worker；并发请求下拖慢/阻塞 SSE、心跳等所有请求。属于一致性与尾延迟问题，不是逻辑错误。
- 建议：把 `hub.remove` 整体包进 `blocking::run`；`p_config`、`p_suggestion` 的落盘/历史重建同样下放；`g_archived`/`g_commands`/`g_session_models` 的磁盘读包 `blocking::run`；在 code review 清单里加一条可 grep 的约束。

### F9 [中] 模型列表路由的 6 秒超时后阻塞任务仍在跑，重复请求会堆积阻塞线程
- 位置：crates/freehand-server/src/http/routes_settings.rs:1223-1237、routes_settings.rs:1640-1651、routes_settings.rs:2008-2090
- 现状：`models_now` 与 `chat_discovery`/`local_discovery` 都 `spawn_blocking` 后只 `tokio::time::timeout(6s)`；注解明确“超时后阻塞任务在后台继续”。而 `reqwest::blocking::Client` 的超时是 5 秒、`ensure_slugs` 同步 catalogue 可能有更多重试，页面在首屏会反复请求 `/api/models`（代码注释也说曾出现 3 秒重试）。
- 问题/后果：慢/黑洞网络下，每个请求都新建一个阻塞任务（tokio blocking 池默认最多 512 线程），可被本机页面或任何持 token 的调用者快速打满，拖垮所有其他 `blocking::run` 路由（含 SSE 之外的绝大多数 API）。
- 建议：对 `ensure_slugs`/discovery 加进程内 single-flight（同一 key 只允许一个在飞任务，其他人等待同一结果或直接走 fallback）；超时路径不再新建任务；给阻塞池并发设上限并加一条“并发 50 个 /api/models 只产生 1 次网络调用”的测试。

### F10 [中] PTY 终端表的并发与失败路径：上限可被突破、启动失败后终端滞留
- 位置：crates/freehand-server/src/pty.rs:284-307（`start`）、pty.rs:101-104（`count`）、pty.rs:176-187（`close`）
- 建议：在单次持锁内完成“检查+spawn+插入”（像 `close` 那样一次 `lock_table`）；写命令失败时回滚（`terminals.remove` + `close()`）；补并发启动到 13 的测试与“写命令失败不留下终端”的测试。

### F11 [低] html_preview 监听失败静默返回 port 0 的 URL；授权表 128 上限淘汰最老项使已打开的 iframe 失效
- 位置：crates/freehand-server/src/html_preview.rs:110-135、html_preview.rs:86-108
- 现状：`ensure_listener` 在 `bind`/`local_addr` 失败时返回 `127.0.0.1:0`，`url()` 据此拼出不可用地址给前端（无任何错误信号）；`roots.len() >= MAX_GRANTS` 时 `roots.remove(0)`，被淘汰的 grant 对应的既有 iframe/资源请求立即 404。
- 问题/后果：低概率 bind 失败表现为 iframe 白屏且无诊断；长时间使用、预览过 129 个不同目录后，早先打开的文档页刷新即失效。
- 建议：`url()` 返回 `Result`/`Option`，让调用方变成 500 并带可诊断文案；改用 LRU（淘汰前检查是否存在活跃引用）或提高上限；补淘汰行为的测试。

### F12 [低] SSE 响应缺全局安全头，与 `reply.rs` 的信封契约不一致
- 位置：crates/freehand-server/src/sse.rs:314-339 与 crates/freehand-server/src/http/reply.rs:22-45
- 现状：`reply()` 保证每个响应带 `Cache-Control: no-store`、`X-Content-Type-Options: nosniff`、`Referrer-Policy: no-referrer`；`sse::response` 自己构造响应头，只设了 Content-Type/Cache-Control/Connection，漏了 `nosniff` 和 `Referrer-Policy`。
- 问题/后果：安全头契约出现例外。低。
- 建议：抽一个共享的“安全头”构造函数给 `reply()` 与 SSE 共用，并在契约测试里遍历所有响应类型断言三个头。

### F13 [低] `log_target` 只对明文前缀 `ticket=`/`token=` 脱敏，等价拼写会把凭据写进 web.log
- 位置：crates/freehand-server/src/server.rs:441-460
- 现状：`pair.starts_with("ticket=")` / `starts_with("token=")`。查询键可被 percent-encode（`%74icket=…`）、大小写不同（`TOKEN=`）时不会被替换而原样写入 `[web] …` 日志（daemon 保留 `web.log` 与 `.1`）。
- 问题/后果：本机任何能读 `~/.freehand` 日志的进程可获得短期票据/会话 token；注释明确说脱敏是为了避免凭据落盘，这是实现缺口。低。
- 建议：先按 `&` 切分，再对键做与 `query_first` 相同的 percent-decode + 小写后比较；对命中键统一输出 `key=…`；加对 `%74icket=`、`TOKEN=` 的测试。

### F14 [低] `excerpt` 用 `to_lowercase()` 后的字符下标去切原串，Unicode 大小写扩张行会切错位置
- 位置：crates/freehand-server/src/http/routes_search.rs:537-549
- 现状：`lower = line.to_lowercase()` 后在其字符数组上找匹配位置 `at`，再用 `at` 去 `line.chars()` 上切片。对 `İ` 等小写后变成两个 code point 的字符两者下标不同，摘录会错位（有 `min` 保护不会 panic）。
- 问题/后果：搜索结果摘录展示错误（不崩溃）。低。
- 建议：在 `lower` 上定位后映射回原串的字符区间，或直接对 `lower` 切片并保留边界；加含 `İ` 的单测。

### F15 [低] `g_pdf` 先把文件整个读入内存再比较 30MB 上限
- 位置：crates/freehand-server/src/http/routes_extras.rs:48-58
- 现状：先 `file_preview`（内有 metadata 大小检查）拿到 `kind == pdf`，随后 `blocking::io(|| std::fs::read(&file))` 全量读入，再在 :56 比较 `len() > 30_000_000`；读取本身没有上限。
- 问题/后果：TOCTOU 下可把超大文件读进内存再拒绝；与 `read_capped`（routes_files.rs:770-784）的“边读边限”做法不一致。
- 建议：复用 `read_capped(&file, PDF_MAX)`；补“通过 metadata 后被替换为更大文件”的测试。

### F16 [低] `kept_pictures` 不再校验 `image_max`
- 位置：crates/freehand-server/src/http/routes_session.rs:312-335、routes_session.rs:293-295
- 现状：`posted` 图片在 :282-287 检查 `bytes.len() > hub.config.image_max`，但从会话 `images/` 目录按名字重发的 `kept_pictures` 未做同样检查，`fs::read` 整个文件。
- 问题/后果：若 `images/` 中出现 >4MB 文件，重发会绕过 4MB 限制占用内存并可能被上游拒绝，呈 500 而非本地 413。
- 建议：`kept_pictures` 内做 `metadata().len() > image_max` 检查并返回相同 413 文案；两处共用 helper。

### F17 [低] `pty::Terminal::read` 每次轮询都重建整段滚动输出，前端 60ms 轮询放大 CPU
- 位置：crates/freehand-server/src/pty.rs:196-218、crates/freehand-server/web/panels.js:548-556
- 现状：`read(after)` 持锁后 `buffer.output.chars().skip(skip).collect::<String>()`，对 1,000,000 字符滚动缓冲每次都从头扫描；前端在有输出时每 60ms 轮询。
- 问题/后果：终端输出大时每次 `GET /api/workbench/terminals` 做 O(scrollback) 遍历并分配新字符串，CPU 浪费。
- 建议：缓存字符→字节偏移映射，直接按字节切片；前端轮询节奏自适应。

### F18 [低] `host_is_own` 只接受精确小写 `127.0.0.1`/`localhost`
- 位置：crates/freehand-server/src/http/auth.rs:37-47
- 现状：`format!("http://{host}")` 与两个字面量逐字节比较；`Host: [::1]:P`、`Host: LOCALHOST:P` 都 403。
- 问题/后果：桌面壳或用户用 IPv6 回环地址会得到 `Not this server's host.`（收紧方向，不是安全洞）。低。
- 建议：文档明确仅支持 IPv4 回环，或规范化 host 大小写并允许 `[::1]:port`。

### F19 [低] 重复实现与可维护性
- 位置：`open_store`：http/routes_rewind.rs:417-430 与 http/routes_extras.rs:461-473；`body_location`：http/routes_settings.rs:1583-1590 与 http/routes_misc.rs:190-198；`front_matter`：http/routes_settings.rs:672 与 http/routes_search.rs:386；`skills`：http/routes_settings.rs:598 与 http/routes_search.rs:314；`py_str_of_value`：control/mod.rs:177、http/routes_settings.rs:2213 等 4 处；`percent_decode`/`unquote`/`quote`：server.rs:404、routes_files.rs:246、html_preview.rs:420/434；`write_json`/`write_json_atomic`：control/session.rs:25/50、hub.rs:582
- 现状：同名/同义函数各自演化（`write_json` 用固定 `.tmp`、`write_json_atomic` 用唯一名；两个 `unquote` 细节不同）。
- 问题/后果：修复遗漏（F4/F6 各要改两处）、行为漂移、测试重复。
- 建议：把路径解码、JSON 字符串化、原子写、`open_store`、`body_location` 提到 `freehand_core`/`freehand_session` 或 `control` 单一实现。

## 本轮迭代需求建议（按优先级，可落地、可验收）

1. **停止 `!command` 的两个缺陷（F1+F2）**：补全 `run_shell_for` 等待循环里的停止动作；POSIX 改进程组信号、Windows 保留 job/taskkill；`collect` 改为有界的头尾缓冲。验收：新增单测“pid 登记前 Stop 会终止子进程”“输出 100MB 命令内存中只保留 ≤128KB”“POSIX 下孙进程随 Stop 退出”，且 `routes_terminal.rs` 无 `{}` 空分支。
2. **收紧模型发现 SSRF 守卫（F3）**：IPv4-mapped IPv6 与 6to4/Teredo 一律拒绝；解析失败 fail-closed；把校验后的 IP 钉死给 reqwest（或直接对 IP 建连）。验收：≥8 条 `discovery_ip_allowed`/`discovery_address_allowed` 用例（`::ffff:169.254.169.254`、`[::ffff:a9fe:a9fe]`、`metadata.google.internal`、不可解析域名、私网允许），并有端到端测试证明解析后改为 link-local 不会发出请求。
3. **统一原子写与配置 RMW 锁（F4+F6）**：`write_settings`/`save_setting` 改为唯一临时名 + fsync + `config.lock`，`open_store` 改为只读构造或至少原子回滚并合并两份实现。验收：并发 20 个设置写入无丢失更新；进程被杀后 `config.json` 仍可解析；只读快照视图后 `snapshots.json` 逐字节不变。
4. **消除运行时线程上的阻塞 IO 与静默降级（F7+F8+F9）**：`p_delete`/`p_config`/`p_suggestion`/`g_archived`/`g_commands`/`g_session_models`/`p_mcp` 移入 `blocking::run`；搜索/文件列表失败返回 500；`/api/models` 加 single-flight。验收：静态扫描 async fn 内直接 `fs::*`/`save_setting` 为 0；两条搜索路由有失败→500 测试；并发 50 个 `/api/models` 仅 1 次上游请求。
5. **资源上界（F5+F10+F17）**：`history` 缓存改有界 LRU 并加可靠失效；PTY `start` 单次持锁检查+插入并失败回滚；`Terminal::read` 增量切片。验收：缓存淘汰与同长改写失效单测；并发 13 个 `terminal start` 严格 12 成功 1 个 409；终端大输出下 `/api/workbench/terminals` 响应时间不随滚动缓冲线性增长。
6. **补齐安全头与日志脱敏契约（F12+F13+F14）**：SSE 走共享安全头；`log_target` 解码后脱敏；`excerpt` 用映射后的字符区间。验收：契约测试遍历所有响应断言三个安全头；`log_target` 覆盖 `%74icket=`/`TOKEN=`；含 `İ` 的搜索摘录单测不丢字不重复。

## 未能覆盖/存疑

- `web/app.js`（6.4k 行）只逐段读了 SSE 重连、markdown 渲染、剪贴板/诊断、启动流程与定时器段落，未通读全部事件渲染与输入处理；`md.js` 只核对“先转义再放标签”的主干与链接/文件链接策略，未逐行审计数学公式与代码高亮分支。
- `control/turn.rs`（1.1k 行）与 `control/actions.rs` 的 rewind/undo 细节只读了调度、取消、快照门与 branch 关键路径，未逐行核对与 Python 的对应；`control/mod.rs` 的 `summarize`/`overview`/`projects` 未细读。
- 未运行任何测试或构建（按约束），“哪些测试存在/缺失”是基于 `#[cfg(test)]` 模块的静态判断，可能与 `tests/` 集成目录有出入。
- `html_preview` 的 CSP/`sandbox allow-scripts` 与同目录多文档共享同一 grant 的威胁模型只做合理性判断；`linked_file` 中 `in_related_worktree`（routes_files.rs:203）的范围取决于 `freehand-workbench` 实现，本次未展开。
- `discovery_address_allowed` 中 `to_socket_addrs` 的阻塞调用位于 `spawn_blocking` 内，但未评估最坏 DNS 超时下对阻塞池占用的影响。
