# 审计报告：extras/desktop/gates

## 结论

可选层 `freehand-extras` 与桌面壳整体结构清晰、注释与测试密度高，主要风险集中在**进程生命周期/端口状态的一致性**、**状态文件的原子性与并发写**、以及**门禁脚本的跨平台与盲区**。桌面壳在服务被 watchdog 重启后几乎必然失联（新端口与旧 `service_port`/`SERVICE_PORT` 不一致，导航与 IPC 双重拒绝）；`install_update`/`check_updates` 在 UI 线程做阻塞网络与整文件哈希，会冻结界面。`desktop-state.json` 采用截断式写入且主线程与窗口事件线程不共享同一把锁，异常/并发下会丢状态，非对象 JSON 还会让 `Value` 索引 panic。`desktop/src-tauri/src` 在 `tools/parity_guard.py` 的反作弊扫描中被错误地整目录跳过，两个统计脚本在 POSIX 上输出 0 行；这些门禁"绿"并不代表真的检查过。审批门在 `extras.json` 损坏时 fail-open（静默放行），与主进程的 fail-closed 不一致；另有 `as u8` 截断退出码、doctor 的 PATH 判断恒真等正确性缺陷。

## 发现（按严重度排序）

### F1 [高] 服务被 watchdog 重启换端口后，导航与 IPC 桥永久失效
- 位置：desktop/src-tauri/src/main.rs:207-220（`on_navigation` 捕获 `service_port`）、main.rs:328-334（`SERVICE_PORT.store`）、main.rs:343-364（`trusted_caller`）；crates/freehand-cli/src/web.rs:166（`BoundServer::bind(hub, loopback(0))`）
- 现状：`--serve` 子进程绑定 `127.0.0.1:0`，每次启动都是新的随机端口。`on_navigation` 闭包和静态 `SERVICE_PORT` 只在窗口创建时由首次 `url` 写入一次；`spawn_watchdog`（main.rs:253-296）与 `ask_to_recover`（main.rs:300-325）重启服务后调用 `window.navigate(new_url)`，并 `let _ = ...` 丢弃结果。
- 问题/后果：新 URL 的端口与闭包里的旧端口不等，`navigation_allowed` 返回 false，导航被静默取消；即使导航成功，`trusted_caller` 也因 `SERVICE_PORT` 仍是旧端口拒绝页面所有桥调用（`set_language`/`notify`/`restart_service` 全返 refused）。watchdog 日志里还会出现 "navigated to the replacement service" 与实际状态不符，误导排障。用户看到的是一个永远停在旧文档、所有按钮无响应的窗口。
- 建议：把服务端口放进 `AtomicU16`（或 `Mutex<Option<u16>>`）并让 `on_navigation` 与 `trusted_caller` 读同一个值；重启成功后同步更新再 `navigate`；`navigate` 失败要 `shell_log` 并进恢复对话框。补一个桌面壳单测覆盖"端口变更后 `navigation_allowed`/`trusted_caller` 跟随"（把校验逻辑下移到 `freehand-desktop-core` 便于测）。

### F2 [高] 更新检查/安装在主线程上做阻塞网络与整文件读入内存
- 位置：desktop/src-tauri/src/menu.rs:451-497（`check_updates_for_menu()` 与 `install_update_impl(url)` 在 `on_menu_event`/对话框回调里同步调用）、main.rs:188-273（`install_update_impl` 用 `quiet_command("curl").status()`，main.rs:245 `std::fs::read(&installer)` 整文件读入做 SHA-256）、main.rs:99-129（`fetch_text` 同步 curl）
- 现状：`check_updates` 的 IPC 命令是同步 `#[tauri::command]`（也会阻塞），菜单路径则直接在 UI 线程执行；下载没有进度、没有超时参数，校验时把整个安装包读成一个 `Vec<u8>`。
- 问题/后果：离线或慢网时菜单一点即冻结整个窗口（Windows 显示"未响应"），下载期间无法取消；`std::fs::read` 对大安装包造成内存峰值，`curl` 无 `--max-time/--connect-timeout` 可无限挂住。另外 `install_update_impl` 末尾 `spawn` 安装器后 300ms `process::exit(0)`（main.rs:262-270），若安装器启动失败/需要时间，用户只看到窗口消失，且临时安装包不会清理。
- 建议：把 `check_updates_impl`/`install_update_impl` 改为 `async` + `spawn_blocking`；给 curl 加 `--connect-timeout`/`--max-time`（或 `--speed-limit`）；哈希改成流式分块读（或 `sha2` 逐段 `update`）；安装器 `spawn` 后检测进程存活再退出，失败时回滚提示并清理临时文件。

### F3 [高] `desktop-state.json` 非原子写、跨线程丢更新、非对象内容会 panic
- 位置：desktop/src-tauri/src/main.rs:326-342（`read_state`/`write_state`）、main.rs:275-297（`save_ui_state_impl`/`remember_folder_impl`）、main.rs:378-403（`set_shortcuts_impl`/`set_language_impl`）、menu.rs:610-633（`save_window` 持 `STATE_LOCK`）
- 现状：`write_state` 直接 `std::fs::write(path, raw)`（截断后写，无临时文件+rename）；`read_state` 解析失败一律返回 `{}`。`menu::save_window` 用了 `STATE_LOCK`，但 `main.rs` 的四个读改写路径都没拿这把锁（恰好形成锁的假象）。`state["shortcuts"]=...`、`state["window"]=...`、`state["folder"]=...`、`state["lang"]=...` 直接对 `Value` 做字符串下标写。
- 问题/后果：(a) 写入中途崩溃/断电得到半截 JSON，下次启动静默变 `{}`，快捷键、语言、目录、窗口位置全部丢失且无提示；(b) IPC 线程写 `save_ui_state` 与窗口事件线程（节流 1s）写 `save_window` 交错时后写者覆盖先写者，用户的目录/UI 状态会被窗口几何写回旧值；(c) 若文件内容被改成 `[]`/`null`/`"x"`（手工编辑、别的工具写坏），`read_state` 返回该非对象 `Value`，随后 `Value::index_mut(&str)` 会 **panic**（Tauri IPC 线程/菜单线程），与 `read_state` "永不失败"的假设矛盾。
- 建议：抽出唯一的 `update_state(f: impl FnOnce(&mut Map))`：先拿同一把（可重入/进程内全局）锁、读成 `Map`（非对象视为空并备份受损文件）、改、写临时文件后 `rename`；所有调用点统一走它。补测试：并发 100 次两个写者不丢键、半截 JSON/`[]` 内容不 panic、损坏文件被备份。

### F4 [中] 审批门在 `extras.json` 损坏时 fail-open（静默失去保护）
- 位置：crates/freehand-extras/src/gate.rs:183（`config::load(...).unwrap_or_default()`）
- 现状：门禁进程读取 `extras.json` 失败时用 `Extras::default()`（`approval.enabled=false`）；而主包装进程在 main.rs:283-289 对同一错误是 exit 2 fail-closed。
- 问题/后果：`extras.json` 被写坏（例如半截写入）或权限异常时，用户以为审批门开着，实际所有 `rm -rf` 都直接放行；两处行为互相矛盾。
- 建议：`gate::run` 对 `config::load` 的错误改为**拒绝执行**（打印原因、返回 126/127），或至少按"启用=deny"处理；加一条单测覆盖"配置不可解析 → 命令被拒"。

### F5 [中] `tools/parity_guard.py` 的反作弊扫描完全跳过 `desktop/src-tauri/src`
- 位置：tools/parity_guard.py:103-126（第 112 行 `if root.name == "src-tauri" and parts[1:2] != ("src",): continue`）；另见第 124 行 `text.split("#[cfg(test)]", 1)[0]`
- 现状：对 `desktop/src-tauri/src/main.rs`，`parts = ("desktop","src-tauri","src","main.rs")`，`parts[1:2] == ("src-tauri",) != ("src",)` 恒成立，于是桌面壳每个源文件都被 `continue` 跳过（本意应是判断 `parts[2:3]`）。`notes` 里仍会打印 `anti-cheat: N production source file(s) checked`，但面板计数里没有桌面壳。另外 `split("#[cfg(test)]",1)[0]` 只要文件前部出现一处 `#[cfg(test)]` 辅助函数，后面所有生产代码就不再被扫描。
- 问题/后果：反作弊门禁（禁止 spawn python / 嵌入语料 ≥48 字符字面量）对桌面壳形同虚设；`src-tauri` 恰是唯一允许 `Command::new("powershell")` 等外部进程的地方，盲区风险最高。
- 建议：改为 `parts[2:3] != ("src",)`（或用 `path.is_relative_to(ROOT/"desktop"/"src-tauri"/"src")` 直接白名单）；把"被检查文件列表"写进备注并断言至少包含 4 个 desktop 文件；`#[cfg(test)]` 截断改用与 `xtask/src/selfcheck.rs::production_prefix` 相同的 `mod tests` 定位逻辑，并加自测。

### F6 [中] `contract_extract.py` 与 `measure_byte_assertions.py` 在 POSIX 上静默统计为 0
- 位置：tools/contract_extract.py:104（`if "\src\\" not in str(path) and "\tests\\" not in str(path): continue`）、tools/measure_byte_assertions.py:48（同款）
- 现状：过滤条件写死了 Windows 反斜杠分隔符，Linux/macOS 上 `str(path)` 是 `/`，所有文件被跳过。
- 问题/后果：两个"测量脚本"在非 Windows 机器上输出 `tests=0` / `assertions: 0 {}` 并返回 0，看起来像正常结果，据此得出的"字节断言分布"决策会建立在空数据上。
- 建议：改用 `path.parts` 判断（`"src" in path.parts or "tests" in path.parts`），且当 `rows` 为空时报错退出 1；补一条用 `tmp_path` 造 `/` 风格路径的自测。

### F7 [中] 退出码 `as u8` 截断，Windows 大退出码会变成"成功"
- 位置：crates/freehand-extras/src/main.rs:366（`ExitCode::from(status.code().unwrap_or(1) as u8)`）；gate.rs:211 同款
- 现状：Windows 进程退出码是 32 位（如 `0xC0000005`、`3010`、`256`），取低 8 位后可变成 0。
- 问题/后果：`status.code() == 256` → 包装器返回 0，上游/脚本会认为 `freehand` 成功；路由状态记录（main.rs:359-363）用的是原始 `code == 0`，与之不一致。gate 里真实 shell 返回 256 也会被当作 0 告知调用方。
- 建议：不能表示时统一映射为非 0（例如 `code == 0 => 0, code in 1..=255 => code as u8, _ => 1`），并加单测。

### F8 [中] `--doctor` 的"核心程序存在"判断恒真
- 位置：crates/freehand-extras/src/report.rs:87（`if freehand.is_file() || std::env::var_os("PATH").is_some()`）
- 现状：只要环境里有 `PATH`（几乎总有），即使 `freehand` 根本找不到（main.rs:249 回退为 `PathBuf::from("freehand")`，`is_file()` 为 false）也打印 "核心程序 freehand：freehand" 并记为 ok。
- 问题/后果：自检给出假阳性，用户带着未安装核心程序的安装包运行 `--doctor`，得到"全部就绪"。
- 建议：复用 `find_freehand()`（或抽出 `freehand_desktop_core` 风格的可测函数）：只有 `is_file()` 或真正在 PATH 各目录中命中才算 ok，否则输出 `[x]`；补"PATH 存在但无 freehand → doctor 返回 false"的测试。

### F9 [中] `--serve` 单线程串行处理 + 5 秒读超时：本地任意进程可让状态页拒绝服务
- 位置：crates/freehand-extras/src/serve.rs:48-55（`for stream in listener.incoming()` 同步 `handle_connection`）、serve.rs:59-73（`read_request` 循环每次 `read` 最多阻塞 5s，`raw` 最多约 18 KiB）
- 现状：一次只服务一个连接，读超时的等待在监听循环里；`/api/status` 每次请求都 `sessions_stats` 扫一遍 `sessions/` 下每个会话（report.rs:248-282）。
- 问题/后果：本机任意进程开一个连接发半截请求即可阻塞其他客户端 5 秒，反复即可饿死状态页；`sessions/` 很大时每次刷新（5s meta refresh）都做全量目录扫描与 JSON 解析。
- 建议：给每个连接设总时限并加线程/连接上限（或至少 `set_nonblocking` + 短超时、超过 N 个并发直接关闭）；会话统计加 mtime 缓存或按需只在 `/api/status` 计算并缓存 1-2 秒。

### F10 [中] 向导先保存密钥再做预算校验/写配置，失败后状态不一致
- 位置：crates/freehand-extras/src/setup.rs:157-175（`save_key` 在 158-161，预算解析在 163-175）、setup.rs:207（`config::save` 最后）
- 现状：密钥在 158 行就通过 `freehand login` 写入 `auth.json`；随后预算非法会 `Err` 返回（测试 `a_bad_daily_budget_is_refused_before_anything_is_written` 只断言 `extras.json` 不存在）。
- 问题/后果：用户看到"日预算必须是正整数"报错并被要求重跑，但密钥已经落盘；重跑换了渠道时旧密钥残留。另外 `ask()` 在 EOF（`read_line` 返回 `Ok(0)`）时静默采用默认值（setup.rs:101-109），把空输入管进向导会自动选 openai 并**启用审批门**。
- 建议：先完成全部输入与校验（含预算）再执行 `save_key` 和 `config::save`；`ask()` 区分 EOF（返回 `Err`/中止）与空行（取默认）；补"预算非法时 `save_key` 未被调用"与"EOF 中止向导"的测试。

### F11 [中] 审批规则匹配过窄：漏报常见写法、误报 `--force-with-lease`
- 位置：crates/freehand-extras/src/gate.rs:20-61（`RULES` 与 `danger`）
- 现状：按小写子串匹配，仅列举 `rm -rf`/`rm -fr`/`rm -r -f` 等固定拼写；`git push --force` 是 `git push --force-with-lease` 的前缀。
- 问题/后果：漏报：`rm  -rf /`（多空格）、`rm -r --force`、`rm --recursive --force`、`rm -rf` 换行/制表、`format d:`（只匹配 `format c:`）、`powershell -c "remove-item -recurse"` 里的引号形式。误报：`git push --force-with-lease` 属于安全的强推变体却被拒，用户被迫 `--yolo` 而绕过整层。规则本身是"安全带不是沙箱"（注释已说明），但漏/误报比例会影响用户是否愿意一直开着。
- 建议：改为按词元/正则匹配：rm 的短选项组合（同时含 r 与 f，任意顺序）或长选项 --recursive 与 --force 同时出现；git push 规则显式排除 --force-with-lease 与 --force-if-includes；format 匹配任意盘符（format 加盘符加冒号）；把这些正反例写成表驱动单测（当前只有 5 条断言）。

### F12 [中] `drag-report.json` 写进源码目录（编译期路径），生产构建也在写
- 位置：desktop/src-tauri/src/drag.rs:265-298（`report_path()` 用 `env!("CARGO_MANIFEST_DIR")`；`append_report` 每次 drop/read/shim 事件都会整文件读+改+写，`events.remove(0)` O(n)）
- 现状：注释说"evidence for acceptance"，但这段逻辑无条件编译进 release；安装版里 `CARGO_MANIFEST_DIR` 指向构建机路径，写入要么失败（被 `let _ =` 吞掉）要么在开发机污染工作区（形成未跟踪文件）。
- 问题/后果：生产环境无意义 IO（每次拖拽多次全文件重写，上限 200 条约数百 KB），且与"只读审计/干净仓库"的门禁冲突（`git status` 出现 `drag-report.json`）；进程间没有锁，两个窗口/实例并发写会互相覆盖。
- 建议：用 `#[cfg(debug_assertions)]` 或 `FREEHAND_ALLOW_REPORT` 开关包起来（与 `report_impl` 一致），路径改用 `service_home()`；保留上限时用 `VecDeque` 或 `drain(..len-limit)`；补"release 构建不产生文件"的约束说明。

### F13 [中] `tools/selfcheck.py` 与 `xtask/src/selfcheck.rs` 已经漂移（Python 版误报、非严格时永远退出 0）
- 位置：tools/selfcheck.py:252-262（`check_state_paths` 无 `.state` 豁免、不剔除 `#[cfg(test)]`）、tools/selfcheck.py:591（`return 1 if "--strict" in sys.argv else 0`）；对照 xtask/src/selfcheck.rs:317-358
- 现状：Rust 移植加了 `.join(".state").` 豁免和 `production_prefix` 截断，Python 版没跟上；对现有代码 `report.rs:258`、`serve.rs:287` 会误报 `[state-path]`。且默认（无 `--strict`）即使有 problems 也返回 0。
- 问题/后果：两套门禁结论可能相反，CI/本地各自跑出不同结果；默认 0 退出让"看到 problems 但脚本 exit 0"骗过 `set -e` 流程。
- 建议：二选一：要么删掉 Python 版并把 `selfcheck.py` 的独有检查（文档/上游）整体迁进 xtask；要么在下一次改动前先用"同一输入两份输出逐行 diff"的测试钉住一致性，并让非严格模式至少返回 1（或要求显式 `--lenient`）。

### F14 [低] `notify.rs` 的去重表整体清空会在长会话里重复弹同一通知
- 位置：desktop/src-tauri/src/notify.rs:208-218（`if set.len() >= SEEN_CAP { set.clear(); }`）、notify.rs:168-178（每次 show 起一个 8.5s 线程）
- 现状：达到 512 条后整表清空而不是逐出最旧项；每个 `show` 与 `schedule_hide` 各起线程且不可取消。
- 问题/后果：清空后刚弹过的 id 又会被当作新通知；高频通知会同时堆出多个 sleep 线程（虽为 8.5s 量级，但无上限）。
- 建议：改成 `VecDeque`+`HashSet` 的 FIFO 淘汰；用一个长期线程 + 时间轮/`Condvar` 处理隐藏，或至少限制并发线程数。

### F15 [低] `xtask/src/selfcheck.rs::production_prefix` 可能按字节切在 UTF-8 字符中间而 panic
- 位置：xtask/src/selfcheck.rs:346-358（`&text[pos.saturating_sub(80)..pos]`）
- 现状：`pos` 是 `find("mod tests")` 的字节偏移，`pos-80` 不保证是字符边界；本仓库大段中文注释的 `.rs` 一旦在 `mod tests` 前 80 字节内有非 ASCII，`cargo xtask check` 会 panic 而不是给出问题列表（当前树未触发，已用 node 核查所有 crate 源文件）。
- 建议：用 `text.char_indices()` 或 `text.floor_char_boundary`（1.82+）/ 手写回退到边界；加单测含多字节字符。

### F16 [低] `tools/rust_build.py` 清理范围过宽且硬编码本机环境
- 位置：tools/rust_build.py:31-64（硬编码 `E:\Agent\.cargo-home`、MSVC `14.44.35207`、`10.0.22621.0`）、rust_build.py:77-80（对 `temp.parent` 下所有 `rustc*`/`rmeta*`/`.tmp*.temp-archive` 兄弟目录加入删除列表）
- 现状：清理时枚举整个临时目录的兄弟项，不核对属主/时间。
- 问题/后果：并行运行另一个 cargo 构建时可能删掉对方的暂存目录；换机器/换 MSVC 版本后 `INCLUDE`/`LIB` 全部失效而报错难以定位。
- 建议：只删除日志里明确点名的 `temp` 及同前缀的邻居（或按 mtime 过滤），环境变量用 `vswhere`/`CARGO_HOME` 探测并在找不到时明确报错。

### F17 [低] `tools/release.ps1` 把 GitHub token 放进 curl 命令行
- 位置：tools/release.ps1:99-108（`$args = @(... '-H', "Authorization: Bearer $token", ...)`）、第 86-88 行（从 GCM 读 token）
- 现状：token 作为进程参数传给 `curl.exe`。
- 问题/后果：同机器上任何进程可从进程列表读到 token（Process Explorer/WMI 可见）；脚本只用 `-s` 未用 `--fail`，GET/POST 出错靠后续解析兜底，错误信息直接 `throw $created` 可能把响应内容打屏。
- 建议：改用 `curl -H @headerfile`（临时文件限制 ACL）或 PowerShell `Invoke-RestMethod`；加 `--fail-with-body`；错误输出截断。

### F18 [低] `freehand-rs` 参数解析的边角
- 位置：crates/freehand-extras/src/main.rs:91-98（`--route` 无条件吞下一个参数）、main.rs:65-78（`--serve` 仅纯数字才认作端口）
- 现状：`--route --yolo -p x` 把 `--yolo` 当成路由名，且 `--yolo` 丢失；`--serve 12abc` 把 `12abc` 透传给 freehand 并进入服务模式（静默忽略）。
- 建议：`--route` 下一参数以 `-` 开头时报错；`--serve` 后跟数字开头的非纯数字时报错。

### F19 [低] 重复代码与可维护性
- 位置：desktop/src-tauri/src/main.rs:78-100（`copy_home_tree`）与 main.rs:117-130（`copy_tree`）几乎相同；xtask/src/selfcheck.rs 的 `walk`/`read_text`/`sha256_hex` 与 xtask/src/acceptance.rs:63-82 各一份；`tools/acceptance.py` 与 `xtask/src/acceptance.rs` 双实现。
- 问题/后果：`copy_tree` 少了 ephemeral 过滤（adopt_checkout_home 会把 `.webview-data` 一起拷贝，可能复制数百 MB 缓存）；多个 `sha256_hex`/`walk` 行为细节（是否跳 `target`、是否排序）不一致。
- 建议：桌面壳两个拷贝函数合并为一个带 exclude 谓词的实现；xtask 内抽出 `xtask/src/util.rs`；双实现门禁在 CI 里用"同一快照跑两份并 diff 结果"钉住等价。

## 本轮迭代需求建议（按优先级）

1. **端口热更新**：`SERVICE_PORT` 改可变并让 `on_navigation`/`trusted_caller` 读同一来源；watchdog/恢复路径重启后先更新端口再 `navigate`，失败则记录并弹出恢复对话框。验收：新增 `freehand-desktop-core` 单测覆盖端口变化；手工场景"杀掉服务→自动重启→页面恢复可交互"通过。
2. **更新流程异步化 + 流式校验**：`check_updates`/`install_update` 改 async + `spawn_blocking`，curl 加连接/总超时，SHA-256 流式分块；安装器启动失败不退出且清理临时文件。验收：`cargo test -p freehand-desktop-core -p freehand-desktop` 通过；菜单触发更新时界面可拖动、无"未响应"；离线 10 秒内返回错误句。
3. **统一状态文件读写**：抽 `update_state`（读成 Map、非对象/损坏时备份、临时文件 + rename、同一把锁覆盖 main.rs 与 menu.rs 所有写路径）。验收：新增并发写与损坏文件测试（不丢键、不 panic、坏文件被备份为 `desktop-state.json.bak`）。
4. **门禁修复与去重**：(a) `parity_guard.py` 修正 desktop 目录判断并断言检查文件数；(b) `contract_extract.py`/`measure_byte_assertions.py` 用 `path.parts` 且零结果退出 1；(c) `selfcheck.rs::production_prefix` 按字符边界切片；(d) 明确 `selfcheck.py` 与 xtask 归属，非严格模式不在有问题时返回 0。验收：`cargo xtask check` 与 `python tools/selfcheck.py --strict` 在干净树都通过、在故意注入的中文注释/损坏文件上给出单条问题而非 panic。
5. **审批门 fail-closed 与规则表驱动**：`gate::run` 配置读取失败即拒绝；`RULES` 改正则并排除 `--force-with-lease`、补 `rm --recursive --force`/`format d:` 等正反例；`--doctor` 正确判定 freehand 是否存在。验收：新增至少 8 条危险/安全命令用例与一条损坏 `extras.json` 拒绝用例；`--doctor` 在无 freehand 时退出 1。
6. **`--serve` 并发与缓存 + 向导事务性**：连接设置总超时与并发上限，会话统计加短 TTL 缓存；`setup` 改为全部校验通过后再写密钥与配置，`ask` 遇 EOF 中止。验收：50 个半截连接并发时正常请求仍 1s 内返回；预算非法时 `auth.json` 未被修改；EOF 输入不生成 `extras.json`。
7. **拖动证据与发布脚本收敛**：`drag-report.json` 用 debug/`FREEHAND_ALLOW_REPORT` 门控并写到 `service_home()`；`release.ps1` 不再把 token 放进程参数。验收：release 构建拖拽后仓库无未跟踪文件；`release.ps1` 的 curl 调用不含 `Authorization` 明文。

## 未能覆盖/存疑

- 未运行 `cargo test`/`cargo build`，所有"当前是否触发"的判断基于静态阅读；F3(c) 的 panic 依赖 `desktop-state.json` 被改成非对象，未在真机复现（未启动 GUI）。
- `xtask/src/acceptance.rs`（3198 行）只读了入口、`--strict`/`--out` 逻辑与 M3/M9 片段，没有逐条核对 119 条判据的证据字面量是否仍指向有效断言；`tools/acceptance.py`、`tools/parity/*`（cli/http/session/fuzz/util/normalize 等）、`tools/bench*.mjs`、`tools/upstream_*.py`、`tools/gen_fixtures.py`、`tools/acceptance/m*.py`、`tools/desktop/p0_desktop_automation.ps1` 未逐行通读，只做了模式扫描。
- `freehand-routing`（`config::load/save/save_state/record`、`router::pick`）不在本次范围，但 extras/desktop 的原子性/并发结论依赖它的实现（`config::save_state` 是否原子写、`extras.json` 是否可能半截），建议下一轮补审。
- Windows 特有行为（`CONIN$` 提示、`CREATE_NO_WINDOW` 与 `creation_flags` 覆盖、WebView2 `data_directory` 权限）只在代码层面核对，未经实机验证。
- 未核查 `desktop/src-tauri/permissions/shell.toml`、`capabilities/default.json` 实际内容（仅依赖 main.rs 自测的存在性断言）。
